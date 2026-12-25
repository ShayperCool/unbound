//! Video clips through ffmpeg (the machine's `ffprobe` and `ffmpeg`): a clip's properties, and
//! decoders that bring a clip's frames to textures by number. A decoder keeps an `ffmpeg` process
//! that writes the frames' Y, U and V planes (4:2:0) to a pipe; frames ahead are read in turn, a
//! seek elsewhere restarts it at the frame's time. The planes go to three Alpha8 textures, which
//! Unity's `Hidden/VideoDecode` shader turns into colours, as Unity's players do.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::io::Read;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;

use anyhow::{Context, Result, bail};
use serde_json::{Value as Json, json};

fn rate(text: &str) -> f64 {
    match text.split_once('/') {
        Some((n, d)) => {
            let (n, d): (f64, f64) = (n.parse().unwrap_or(0.0), d.parse().unwrap_or(1.0));
            if d == 0.0 { 0.0 } else { n / d }
        }
        None => text.parse().unwrap_or(0.0),
    }
}

/// A clip's properties: size, frame rate (as a fraction too), frame count, length, audio tracks
/// (their count, and per track its channels, sample rate and language), pixel aspect ratio.
pub fn probe(path: &str) -> Result<Json> {
    let mut command = Command::new("ffprobe");
    // A network source gives up after 15 s without data (a stalled server), as an error.
    if path.contains("://") {
        command.args(["-rw_timeout", "15000000"]);
    }
    let output = command
        .args(["-v", "error", "-count_packets", "-show_entries"])
        .arg(
            "stream=codec_type,codec_name,pix_fmt,width,height,r_frame_rate,nb_read_packets,sample_aspect_ratio,channels,sample_rate\
             :stream_tags=language,alpha_mode:format=duration",
        )
        .args(["-of", "json", path])
        .output()
        .context("Unbound plays video through ffmpeg; `ffprobe` could not be run (is ffmpeg installed?)")?;
    if !output.status.success() {
        bail!(
            "ffprobe cannot read {path}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let root: Json = serde_json::from_slice(&output.stdout)?;
    clip_properties(path, &root)
}

type ProbeAnswer = Arc<Mutex<Option<std::result::Result<Json, String>>>>;

fn probes() -> &'static Mutex<HashMap<u64, ProbeAnswer>> {
    static PROBES: OnceLock<Mutex<HashMap<u64, ProbeAnswer>>> = OnceLock::new();
    PROBES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Starts [`probe`] of a (network) source in its own thread, so the player's thread does not wait
/// for the network; its id for [`probe_poll`].
pub fn probe_start(path: &str) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let answer: ProbeAnswer = Arc::new(Mutex::new(None));
    probes().lock().unwrap().insert(id, answer.clone());
    let path = path.to_string();
    std::thread::spawn(move || {
        let result = probe(&path).map_err(|e| e.to_string());
        *answer.lock().unwrap() = Some(result);
    });
    id
}

/// A started probe's answer once it has one (then forgotten); None while it reads.
pub fn probe_poll(id: u64) -> Option<std::result::Result<Json, String>> {
    let answer = probes().lock().unwrap().get(&id).cloned()?;
    let done = answer.lock().unwrap().take();
    if done.is_some() {
        probes().lock().unwrap().remove(&id);
    }
    done
}

/// Forgets a started probe (its player was released); its thread's answer is dropped.
pub fn probe_forget(id: u64) {
    probes().lock().unwrap().remove(&id);
}

/// [`probe`]'s answer from ffprobe's JSON (`streams`, `format`).
fn clip_properties(path: &str, root: &Json) -> Result<Json> {
    let streams = root["streams"].as_array().cloned().unwrap_or_default();
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .with_context(|| format!("{path} has no video stream"))?;
    let audio_track_info: Vec<Json> = streams
        .iter()
        .filter(|s| s["codec_type"] == "audio")
        .map(audio_track)
        .collect();
    let audio_tracks = audio_track_info.len();
    let rate_text = video["r_frame_rate"].as_str().unwrap_or("0/1");
    let (numerator, denominator) = match rate_text.split_once('/') {
        Some((n, d)) => (n.parse::<u64>().unwrap_or(0), d.parse::<u64>().unwrap_or(1)),
        None => (rate_text.parse::<u64>().unwrap_or(0), 1),
    };
    let fps = rate(rate_text);
    let frames: u64 = video["nb_read_packets"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let duration: f64 = root["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0);
    let (aspect_n, aspect_d) = match video["sample_aspect_ratio"]
        .as_str()
        .and_then(|s| s.split_once(':'))
    {
        Some((n, d)) => (
            n.parse::<u32>().unwrap_or(1).max(1),
            d.parse::<u32>().unwrap_or(1).max(1),
        ),
        None => (1, 1),
    };
    Ok(json!({
        "width": video["width"],
        "height": video["height"],
        "frameRate": fps,
        "frameRateNumerator": numerator,
        "frameRateDenominator": denominator,
        "frameCount": frames,
        "length": duration,
        "audioTracks": audio_tracks,
        "aspectNumerator": aspect_n,
        "aspectDenominator": aspect_d,
        "audioTrackInfo": audio_track_info,
        // A WebM stream with an alpha channel (Matroska's AlphaMode, which ffprobe gives as the tag
        // alpha_mode=1): a VP8 one's alpha is decoded with the pictures.
        "alpha": video["tags"]["alpha_mode"].as_str() == Some("1"),
        "codec": video["codec_name"].as_str().unwrap_or(""),
        // A pixel format with alpha (ProRes 4444, ...): drawn opaque, which the player says.
        "pixelAlpha": video["pix_fmt"].as_str().is_some_and(pixel_format_has_alpha),
    }))
}

/// An audio stream's format, in stream order: its channel count, its sample rate in Hz (ffprobe
/// writes it as text) and its container's language tag as written ("" without one); 0 for what
/// ffprobe does not report.
fn audio_track(stream: &Json) -> Json {
    let sample_rate = match &stream["sample_rate"] {
        Json::String(text) => text.parse::<u64>().unwrap_or(0),
        other => other.as_u64().unwrap_or(0),
    };
    json!({
        "channels": stream["channels"].as_u64().unwrap_or(0),
        "sampleRate": sample_rate,
        "language": stream["tags"]["language"].as_str().unwrap_or(""),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AlphaDecoder {
    None,
    /// Use ffmpeg's default decoder for codecs whose pixel format natively carries alpha
    /// (ProRes 4444, HEVC alpha, PNG, QTRLE, FFV1, etc.).
    Default,
    /// Explicit decoder override required because ffmpeg's built-in VP8/VP9 decoders drop alpha.
    Explicit(&'static str),
}

impl AlphaDecoder {
    fn has_alpha(self) -> bool {
        !matches!(self, AlphaDecoder::None)
    }
}

/// Maximum number of decoded raw video frames prefetched ahead by a decoder's background thread.
const VIDEO_PREFETCH_FRAMES: usize = 3;
/// Maximum number of raw frame buffers retained in a decoder's reusable buffer pool.
const VIDEO_BUFFER_POOL_CAP: usize = VIDEO_PREFETCH_FRAMES + 2;

/// Sequential raw-frame stream consumed by a decoder's background reader thread.
trait VideoPipe: Send {
    /// Reads exactly one frame's worth of planar bytes into `buf`; returns `false` on EOF/error.
    fn read_frame(&mut self, buf: &mut [u8]) -> bool;
}

struct FfmpegPipe {
    stdout: ChildStdout,
}

impl VideoPipe for FfmpegPipe {
    fn read_frame(&mut self, buf: &mut [u8]) -> bool {
        self.stdout.read_exact(buf).is_ok()
    }
}

type ActiveChildSlot = Mutex<Option<(u64, Child)>>;

type PipeOpener = Arc<
    dyn Fn(&str, i64, f64, AlphaDecoder, u64, &ActiveChildSlot) -> Result<Box<dyn VideoPipe>>
        + Send
        + Sync,
>;

fn kill_and_wait_child(slot: &ActiveChildSlot) {
    let child = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((_, mut child)) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Kills and reaps any active child spawned for a generation strictly older than `before_gen`.
/// Prevents a seek race where the caller's post-bump cleanup would otherwise kill the newly
/// spawned child of `before_gen`.
fn kill_and_wait_child_before(slot: &ActiveChildSlot, before_gen: u64) {
    let child = {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|(g, _)| *g < before_gen) {
            guard.take()
        } else {
            None
        }
    };
    if let Some((_, mut child)) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Kills and reaps the active child only if it belongs to `generation`.
fn kill_and_wait_child_matching(slot: &ActiveChildSlot, generation: u64) {
    let child = {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|(g, _)| *g == generation) {
            guard.take()
        } else {
            None
        }
    };
    if let Some((_, mut child)) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn ffmpeg_pipe_opener() -> PipeOpener {
    Arc::new(|path, frame, fps, alpha, generation, active_child| {
        kill_and_wait_child_before(active_child, generation);
        let time = frame.max(0) as f64 / fps.max(1e-6);
        let mut command = Command::new("ffmpeg");
        command.args(["-v", "error", "-nostdin", "-ss", &format!("{time:.6}")]);
        if let AlphaDecoder::Explicit(decoder) = alpha {
            command.args(["-c:v", decoder]);
        }
        let pixels = if alpha.has_alpha() {
            "yuva420p"
        } else {
            "yuv420p"
        };
        let mut child = command
            .args(["-i", path])
            .args(["-an", "-f", "rawvideo", "-pix_fmt", pixels, "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context(
                "Unbound plays video through ffmpeg; `ffmpeg` could not be run (is ffmpeg installed?)",
            )?;
        let stdout = child.stdout.take().context("no ffmpeg output")?;
        let displaced = active_child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace((generation, child));
        if let Some((_, mut old)) = displaced {
            let _ = old.kill();
            let _ = old.wait();
        }
        Ok(Box::new(FfmpegPipe { stdout }))
    })
}

#[derive(Default)]
struct DecoderShared {
    /// Monotonic generation bumped on every start/seek request.
    generation: u64,
    /// Pending start/seek frame requested by the caller.
    seek_target: Option<i64>,
    /// Generation and start frame currently being opened by the worker outside `shared`.
    /// Prevents a spurious `Condvar::wait` wakeup in `frame()` from cancelling an in-progress open.
    opening: Option<(u64, i64)>,
    /// Generation the background reader is currently streaming.
    active_gen: u64,
    /// Next frame index the active pipe is expected to emit.
    stream_next: i64,
    /// Whether the background reader currently owns an active pipe.
    pipe_running: bool,
    /// Prefetched `(frame_index, raw_planar_bytes)` for `active_gen`.
    ready: VecDeque<(i64, Vec<u8>)>,
    /// Reusable raw frame buffers so steady-state playback avoids ~12 MB per-frame alloc/free.
    free_buffers: Vec<Vec<u8>>,
    /// Generation that reached EOF without a subsequent seek.
    eof_gen: Option<u64>,
    /// Spawn error for `generation`, delivered once to the waiting caller.
    error: Option<(u64, String)>,
}

impl DecoderShared {
    fn recycle(&mut self, buf: Vec<u8>, expected_len: usize) {
        if buf.len() == expected_len && self.free_buffers.len() < VIDEO_BUFFER_POOL_CAP {
            self.free_buffers.push(buf);
        }
    }

    fn recycle_ready(&mut self, expected_len: usize) {
        while let Some((_, buf)) = self.ready.pop_front() {
            self.recycle(buf, expected_len);
        }
    }
}

struct DecoderInner {
    path: String,
    width: usize,
    height: usize,
    fps: f64,
    /// Whether and how the stream's alpha plane is decoded alongside YUV.
    alpha: AlphaDecoder,
    frame_bytes: usize,
    opener: PipeOpener,
    shared: Mutex<DecoderShared>,
    cv: Condvar,
    /// Active `(generation, Child)` stored separately from `shared` so shutdown/seek can kill &
    /// reap superseded children immediately to unblock a pending `read_exact` without holding
    /// `shared`, while never killing a newer generation's freshly spawned child.
    active_child: ActiveChildSlot,
    shutdown: AtomicBool,
}

impl DecoderInner {
    fn kill_active_child(&self) {
        kill_and_wait_child(&self.active_child);
    }

    fn kill_child_before(&self, before_gen: u64) {
        kill_and_wait_child_before(&self.active_child, before_gen);
    }

    fn kill_child_matching(&self, generation: u64) {
        kill_and_wait_child_matching(&self.active_child, generation);
    }

    fn worker_loop(self: Arc<Self>) {
        let mut pipe: Option<Box<dyn VideoPipe>> = None;
        let mut pipe_gen: u64 = 0;
        let mut pipe_next: i64 = 0;

        loop {
            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }
            let buf = {
                let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                if self.shutdown.load(Ordering::SeqCst) {
                    break;
                }
                if shared.seek_target.is_some() || (pipe.is_some() && pipe_gen != shared.generation)
                {
                    let target = shared.seek_target.take();
                    let generation = shared.generation;
                    shared.opening = target.map(|t| (generation, t));
                    shared.recycle_ready(self.frame_bytes);
                    shared.pipe_running = false;
                    drop(shared);
                    pipe = None;
                    self.kill_child_before(generation);
                    if self.shutdown.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Some(start_frame) = target {
                        match (self.opener)(
                            &self.path,
                            start_frame,
                            self.fps,
                            self.alpha,
                            generation,
                            &self.active_child,
                        ) {
                            Ok(new_pipe) => {
                                if self.shutdown.load(Ordering::SeqCst) {
                                    drop(new_pipe);
                                    self.kill_child_matching(generation);
                                    break;
                                }
                                let mut shared =
                                    self.shared.lock().unwrap_or_else(|e| e.into_inner());
                                if shared.opening.is_some_and(|(g, _)| g == generation) {
                                    shared.opening = None;
                                }
                                if shared.generation != generation
                                    || self.shutdown.load(Ordering::SeqCst)
                                {
                                    drop(shared);
                                    drop(new_pipe);
                                    self.kill_child_matching(generation);
                                    continue;
                                }
                                pipe = Some(new_pipe);
                                pipe_gen = generation;
                                pipe_next = start_frame.max(0);
                                shared.active_gen = generation;
                                shared.stream_next = pipe_next;
                                shared.pipe_running = true;
                                shared.eof_gen = None;
                                shared.error = None;
                                self.cv.notify_all();
                            }
                            Err(err) => {
                                let mut shared =
                                    self.shared.lock().unwrap_or_else(|e| e.into_inner());
                                if shared.opening.is_some_and(|(g, _)| g == generation) {
                                    shared.opening = None;
                                }
                                if shared.generation == generation {
                                    shared.active_gen = generation;
                                    shared.pipe_running = false;
                                    shared.error = Some((generation, err.to_string()));
                                    self.cv.notify_all();
                                }
                            }
                        }
                    }
                    continue;
                }
                if pipe.is_none() || shared.ready.len() >= VIDEO_PREFETCH_FRAMES {
                    let _guard = self.cv.wait(shared).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                shared
                    .free_buffers
                    .pop()
                    .unwrap_or_else(|| vec![0u8; self.frame_bytes])
            };

            let mut buf = buf;
            let ok = pipe.as_mut().unwrap().read_frame(&mut buf);
            if ok {
                let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                if shared.generation != pipe_gen || self.shutdown.load(Ordering::SeqCst) {
                    shared.recycle(buf, self.frame_bytes);
                    drop(shared);
                    pipe = None;
                    self.kill_child_matching(pipe_gen);
                    continue;
                }
                shared.ready.push_back((pipe_next, buf));
                pipe_next += 1;
                shared.stream_next = pipe_next;
                self.cv.notify_all();
            } else {
                pipe = None;
                self.kill_child_matching(pipe_gen);
                let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                shared.recycle(buf, self.frame_bytes);
                if shared.generation == pipe_gen {
                    shared.pipe_running = false;
                    shared.eof_gen = Some(pipe_gen);
                    self.cv.notify_all();
                }
            }
        }

        drop(pipe);
        self.kill_active_child();
        let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        shared.pipe_running = false;
        self.cv.notify_all();
    }
}

struct Decoder {
    inner: Arc<DecoderInner>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Decoder {
    fn new(
        path: String,
        width: usize,
        height: usize,
        fps: f64,
        alpha: AlphaDecoder,
        opener: PipeOpener,
    ) -> Self {
        let frame_bytes: usize = frame_planes(width, height, alpha.has_alpha())
            .iter()
            .map(|(w, h)| w * h)
            .sum();
        Self {
            inner: Arc::new(DecoderInner {
                path,
                width,
                height,
                fps,
                alpha,
                frame_bytes,
                opener,
                shared: Mutex::new(DecoderShared::default()),
                cv: Condvar::new(),
                active_child: Mutex::new(None),
                shutdown: AtomicBool::new(false),
            }),
            worker: Mutex::new(None),
        }
    }

    fn ensure_worker_started(&self) -> Result<()> {
        let mut slot = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() || self.inner.shutdown.load(Ordering::SeqCst) {
            return Ok(());
        }
        let inner = self.inner.clone();
        let handle = std::thread::Builder::new()
            .name("unbound-video-decode".into())
            .spawn(move || inner.worker_loop())
            .context("spawning background video decoder thread")?;
        *slot = Some(handle);
        Ok(())
    }

    fn shutdown(&self) {
        self.inner.shutdown.store(true, Ordering::SeqCst);
        {
            let _shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
            self.inner.cv.notify_all();
        }
        // Kill the active ffmpeg child before joining so any blocked `read_exact` wakes at once.
        self.inner.kill_active_child();
        let handle = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
        self.inner.kill_active_child();
    }

    fn recycle_buffer(&self, buf: Vec<u8>) {
        let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        shared.recycle(buf, self.inner.frame_bytes);
    }

    /// The three textures Unity's Hidden/VideoDecode reads, each plane's rows top first: Y, U and
    /// V as decoded; with alpha (its YCbCrA passes) the Y texture twice as wide with A in its
    /// right half, and U and V twice as wide with the chroma in their left halves.
    #[cfg(test)]
    fn textures<'a>(&self, data: &'a [u8]) -> Vec<(usize, usize, std::borrow::Cow<'a, [u8]>)> {
        plane_textures(
            self.inner.width,
            self.inner.height,
            self.inner.alpha.has_alpha(),
            data,
        )
    }

    /// Frame `n`'s Y, U and V (and optional A) planes one after the other, top rows first; None
    /// past the end. Served from the background reader's prefetch queue with pooled buffers so
    /// sequential frames never block on `ffmpeg` or allocate ~12 MB raw buffers per frame.
    fn frame(&self, n: i64) -> Result<Option<Vec<u8>>> {
        if n < 0 {
            return Ok(None);
        }
        self.ensure_worker_started()?;
        let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if self.inner.shutdown.load(Ordering::SeqCst) {
                return Ok(None);
            }
            if let Some((err_gen, _)) = &shared.error
                && *err_gen == shared.generation
            {
                let (_, msg) = shared.error.take().unwrap();
                bail!("{msg}");
            }
            if shared.seek_target.is_none() && shared.active_gen == shared.generation {
                let mut discarded = false;
                while let Some(&(idx, _)) = shared.ready.front() {
                    if idx < n {
                        if let Some((_, old_buf)) = shared.ready.pop_front() {
                            shared.recycle(old_buf, self.inner.frame_bytes);
                            discarded = true;
                        }
                    } else {
                        break;
                    }
                }
                if discarded {
                    self.inner.cv.notify_all();
                }
                if let Some(&(idx, _)) = shared.ready.front() {
                    if idx == n {
                        let (_, buf) = shared.ready.pop_front().unwrap();
                        self.inner.cv.notify_all();
                        return Ok(Some(buf));
                    }
                    // `idx > n`: caller sought backwards past the buffered window; restart pipe.
                    shared.generation += 1;
                    let new_gen = shared.generation;
                    shared.seek_target = Some(n);
                    shared.recycle_ready(self.inner.frame_bytes);
                    shared.eof_gen = None;
                    shared.error = None;
                    drop(shared);
                    self.inner.kill_child_before(new_gen);
                    shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
                    self.inner.cv.notify_all();
                    continue;
                }
                // `ready` is empty for the current generation.
                if shared.eof_gen == Some(shared.generation) {
                    if n >= shared.stream_next {
                        return Ok(None);
                    }
                    // Caller sought backward after EOF: restart at `n`.
                    shared.generation += 1;
                    shared.seek_target = Some(n);
                    shared.eof_gen = None;
                    shared.error = None;
                    self.inner.cv.notify_all();
                    continue;
                }
                if shared.pipe_running {
                    let ahead = n - shared.stream_next;
                    if ahead < 0 || ahead as f64 > self.inner.fps * 2.0 {
                        shared.generation += 1;
                        let new_gen = shared.generation;
                        shared.seek_target = Some(n);
                        shared.eof_gen = None;
                        shared.error = None;
                        drop(shared);
                        self.inner.kill_child_before(new_gen);
                        shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
                        self.inner.cv.notify_all();
                        continue;
                    }
                } else {
                    // Cold start (no pipe started yet).
                    shared.generation += 1;
                    shared.seek_target = Some(n);
                    shared.eof_gen = None;
                    shared.error = None;
                    self.inner.cv.notify_all();
                    continue;
                }
            } else if shared.seek_target.is_none() {
                // If the worker is already opening the exact `(generation, n)` we want, keep
                // waiting instead of cancelling the in-progress open on a spurious wakeup.
                if shared.opening != Some((shared.generation, n)) {
                    shared.generation += 1;
                    let new_gen = shared.generation;
                    shared.seek_target = Some(n);
                    shared.eof_gen = None;
                    shared.error = None;
                    drop(shared);
                    self.inner.kill_child_before(new_gen);
                    shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
                    self.inner.cv.notify_all();
                    continue;
                }
            }
            shared = self
                .inner
                .cv
                .wait(shared)
                .unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// [`Decoder::textures`] of a frame of `width` x `height` (with alpha or not); a frame without
/// alpha is not copied.
#[cfg(test)]
fn plane_textures<'a>(
    width: usize,
    height: usize,
    alpha: bool,
    data: &'a [u8],
) -> Vec<(usize, usize, std::borrow::Cow<'a, [u8]>)> {
    let mut planes = Vec::new();
    let mut at = 0;
    for (w, h) in frame_planes(width, height, alpha) {
        planes.push((w, h, &data[at..at + w * h]));
        at += w * h;
    }
    if !alpha {
        return planes
            .into_iter()
            .map(|(w, h, p)| (w, h, std::borrow::Cow::Borrowed(p)))
            .collect();
    }
    let side_by_side = |left: &[u8], right: Option<&[u8]>, w: usize, h: usize| {
        let mut out = vec![0u8; 2 * w * h];
        for row in 0..h {
            out[row * 2 * w..row * 2 * w + w].copy_from_slice(&left[row * w..row * w + w]);
            if let Some(right) = right {
                out[row * 2 * w + w..(row + 1) * 2 * w]
                    .copy_from_slice(&right[row * w..row * w + w]);
            }
        }
        (2 * w, h, std::borrow::Cow::Owned(out))
    };
    let (yw, yh, y) = planes[0];
    let (cw, ch, u) = planes[1];
    let v = planes[2].2;
    let a = planes[3].2;
    vec![
        side_by_side(y, Some(a), yw, yh),
        side_by_side(u, None, cw, ch),
        side_by_side(v, None, cw, ch),
    ]
}

/// Builds the three vertically flipped (bottom-row-first) Unity Alpha8 plane upload buffers in a
/// single pass directly from raw planar `data`, eliminating the intermediate `side_by_side`
/// allocation on alpha video frames.
fn flipped_plane_textures(
    width: usize,
    height: usize,
    alpha: bool,
    data: &[u8],
) -> [(usize, usize, Vec<u8>); 3] {
    let cw = width.div_ceil(2);
    let ch = height.div_ceil(2);
    let y_len = width * height;
    let c_len = cw * ch;
    let y = &data[..y_len];
    let u = &data[y_len..y_len + c_len];
    let v = &data[y_len + c_len..y_len + 2 * c_len];
    if !alpha {
        let flip = |plane: &[u8], w: usize, h: usize| {
            let mut out = Vec::with_capacity(w * h);
            for row in plane.chunks_exact(w).rev() {
                out.extend_from_slice(row);
            }
            (w, h, out)
        };
        return [flip(y, width, height), flip(u, cw, ch), flip(v, cw, ch)];
    }
    let a = &data[y_len + 2 * c_len..y_len + 2 * c_len + y_len];
    let flip_side_by_side = |left: &[u8], right: Option<&[u8]>, w: usize, h: usize| {
        let out_w = 2 * w;
        let mut out = vec![0u8; out_w * h];
        for dst_row in 0..h {
            let src_row = h - 1 - dst_row;
            let dst_base = dst_row * out_w;
            let src_base = src_row * w;
            out[dst_base..dst_base + w].copy_from_slice(&left[src_base..src_base + w]);
            if let Some(right) = right {
                out[dst_base + w..dst_base + out_w].copy_from_slice(&right[src_base..src_base + w]);
            }
        }
        (out_w, h, out)
    };
    [
        flip_side_by_side(y, Some(a), width, height),
        flip_side_by_side(u, None, cw, ch),
        flip_side_by_side(v, None, cw, ch),
    ]
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn decoders() -> &'static Mutex<HashMap<u64, Arc<Decoder>>> {
    static DECODERS: OnceLock<Mutex<HashMap<u64, Arc<Decoder>>>> = OnceLock::new();
    DECODERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Whether an ffmpeg pixel format carries alpha (yuva*, gbrap*, ya8/ya16, ayuv64, vuya and the
/// packed RGB orders with an A).
fn pixel_format_has_alpha(format: &str) -> bool {
    format.starts_with("yuva")
        || format.starts_with("gbrap")
        || format.starts_with("ya")
        || format.starts_with("ayuv")
        || format.starts_with("vuya")
        || ["rgba", "argb", "bgra", "abgr"]
            .iter()
            .any(|order| format.contains(order))
}

/// [`Decoder::planes`] of a frame of `width` x `height` (with alpha or not).
fn frame_planes(width: usize, height: usize, alpha: bool) -> Vec<(usize, usize)> {
    let chroma = (width.div_ceil(2), height.div_ceil(2));
    let mut planes = vec![(width, height), chroma, chroma];
    if alpha {
        planes.push((width, height));
    }
    planes
}

/// Selects how ffmpeg decodes alpha for a stream that carries an alpha channel.
/// VP8 and VP9 require `libvpx`/`libvpx-vp9` because ffmpeg's built-in decoders drop Matroska
/// alpha side-data; codecs with native alpha pixel formats (ProRes 4444, HEVC alpha, PNG, QTRLE,
/// FFV1, etc.) decode directly through ffmpeg's default decoder into `yuva420p`.
fn alpha_decoder(alpha: bool, codec: &str) -> AlphaDecoder {
    if !alpha {
        return AlphaDecoder::None;
    }
    match codec {
        "vp8" => AlphaDecoder::Explicit("libvpx"),
        "vp9" => AlphaDecoder::Explicit("libvpx-vp9"),
        _ => AlphaDecoder::Default,
    }
}

/// Checks whether this machine's ffmpeg has a specific named decoder (cached once per process).
fn ffmpeg_has_decoder(name: &str) -> bool {
    static DECODERS: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
    let set = DECODERS.get_or_init(|| {
        Command::new("ffmpeg")
            .args(["-hide_banner", "-decoders"])
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .filter_map(|l| l.split_whitespace().nth(1).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    });
    let found = set.contains(name);
    if !found {
        tracing::warn!(
            "this ffmpeg has no {name} decoder: videos requiring {name} for alpha are drawn opaque"
        );
    }
    found
}

/// A decoder of a video; its id and whether it decodes the stream's alpha.
pub fn open(
    path: &str,
    width: usize,
    height: usize,
    fps: f64,
    alpha: bool,
    codec: &str,
) -> (u64, bool) {
    let decoder = match alpha_decoder(alpha, codec) {
        AlphaDecoder::Explicit(name) if !ffmpeg_has_decoder(name) => AlphaDecoder::None,
        other => other,
    };
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    decoders().lock().unwrap().insert(
        id,
        Arc::new(Decoder::new(
            path.to_string(),
            width,
            height,
            fps,
            decoder,
            ffmpeg_pipe_opener(),
        )),
    );
    (id, decoder.has_alpha())
}

pub fn close(id: u64) {
    let removed = decoders().lock().unwrap().remove(&id);
    if let Some(decoder) = removed {
        // Shut down outside the global `DECODERS` map lock so other video players never stall.
        decoder.shutdown();
    }
}

/// Decodes frame `n` of a decoder into the Y, U and V textures `handles` (rows bottom first, as
/// Unity's textures are); false past the clip's end.
pub fn frame(id: u64, n: i64, handles: [u64; 3]) -> Result<bool> {
    // Clone the per-decoder `Arc` and immediately release the global `DECODERS` map mutex so
    // pipe reads and seeks on one decoder never block other decoders or main-thread lookups.
    let decoder = {
        let all = decoders().lock().unwrap();
        all.get(&id)
            .cloned()
            .with_context(|| format!("video decoder {id} is not open"))?
    };
    let Some(data) = decoder.frame(n)? else {
        return Ok(false);
    };
    let planes = flipped_plane_textures(
        decoder.inner.width,
        decoder.inner.height,
        decoder.inner.alpha.has_alpha(),
        &data,
    );
    // Return the raw frame buffer to the decoder's pool for zero-allocation reuse.
    decoder.recycle_buffer(data);
    for ((width, height, flipped), handle) in planes.into_iter().zip(handles) {
        crate::state::backend().upload_texture(
            handle,
            crate::render_protocol::owned::Texture {
                width: width as i32,
                height: height as i32,
                format: 3,
                mip_count: 1,
                data: flipped,
                filter_mode: 0,
                wrap_u: 1,
                wrap_v: 1,
                wrap_w: 0,
                aniso_level: 1,
                render_target: false,
                random_write: false,
                auto_generate_mips: false,
                defer_mips: false,
                retain_resolve: false,
                bind_ms: false,
                depth_compare: None,
                samples: 1,
                depth_bits: 0,
                layers: 1,
                dimension: 2,
                logical: None,
                screen_order: false,
                blue_first: false,
                packed: 0,
            },
        );
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ffprobe's JSON for a clip with a video stream and two audio tracks of different formats
    /// (stereo English at 48 kHz, 5.1 French at 44.1 kHz), as `probe`'s `-show_entries` asks.
    const TWO_TRACKS: &str = r#"{
        "programs": [],
        "streams": [
            {"codec_type": "video", "width": 64, "height": 48, "r_frame_rate": "10/1",
             "sample_aspect_ratio": "1:1", "nb_read_packets": "30"},
            {"codec_type": "audio", "sample_rate": "48000", "channels": 2, "r_frame_rate": "0/0",
             "nb_read_packets": "141", "tags": {"language": "eng"}},
            {"codec_type": "audio", "sample_rate": "44100", "channels": 6, "r_frame_rate": "0/0",
             "nb_read_packets": "130", "tags": {"language": "fre"}}
        ],
        "format": {"duration": "3.000000"}
    }"#;

    /// A video-only clip: no audio streams, no tags.
    const VIDEO_ONLY: &str = r#"{
        "programs": [],
        "streams": [
            {"codec_type": "video", "width": 64, "height": 48, "r_frame_rate": "10/1",
             "nb_read_packets": "30"}
        ],
        "format": {"duration": "3.000000"}
    }"#;

    fn parse(text: &str) -> Json {
        clip_properties("clip.webm", &serde_json::from_str(text).unwrap()).unwrap()
    }

    #[test]
    fn audio_tracks_report_their_channels_rate_and_language_in_stream_order() {
        let clip = parse(TWO_TRACKS);
        assert_eq!(clip["audioTracks"], 2);
        assert_eq!(
            clip["audioTrackInfo"],
            json!([
                {"channels": 2, "sampleRate": 48000, "language": "eng"},
                {"channels": 6, "sampleRate": 44100, "language": "fre"},
            ])
        );
    }

    #[test]
    fn a_track_without_a_language_tag_reports_an_empty_language() {
        let text = TWO_TRACKS.replace(r#", "tags": {"language": "fre"}"#, "");
        let clip = parse(&text);
        assert_eq!(clip["audioTrackInfo"][0]["language"], "eng");
        assert_eq!(clip["audioTrackInfo"][1]["language"], "");
        assert_eq!(clip["audioTrackInfo"][1]["channels"], 6);
    }

    #[test]
    fn a_video_only_clip_has_no_audio_track_info() {
        let clip = parse(VIDEO_ONLY);
        assert_eq!(clip["audioTracks"], 0);
        assert_eq!(clip["audioTrackInfo"], json!([]));
    }

    /// The fields earlier hosts answered keep their names and values; only `audioTrackInfo` is new.
    #[test]
    fn the_existing_fields_are_unchanged() {
        for (text, audio) in [(TWO_TRACKS, 2), (VIDEO_ONLY, 0)] {
            let clip = parse(text);
            let mut keys: Vec<&str> = clip
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                [
                    "alpha",
                    "aspectDenominator",
                    "aspectNumerator",
                    "audioTrackInfo",
                    "audioTracks",
                    "codec",
                    "frameCount",
                    "frameRate",
                    "frameRateDenominator",
                    "frameRateNumerator",
                    "height",
                    "length",
                    "pixelAlpha",
                    "width",
                ]
            );
            assert_eq!(clip["width"], 64);
            assert_eq!(clip["height"], 48);
            assert_eq!(clip["frameRate"], 10.0);
            assert_eq!(clip["frameRateNumerator"], 10);
            assert_eq!(clip["frameRateDenominator"], 1);
            assert_eq!(clip["frameCount"], 30);
            assert_eq!(clip["length"], 3.0);
            assert_eq!(clip["audioTracks"], audio);
            assert_eq!(clip["aspectNumerator"], 1);
            assert_eq!(clip["aspectDenominator"], 1);
        }
    }

    #[test]
    fn a_stream_tagged_with_alpha_reports_it_and_its_codec() {
        let text = r#"{"streams": [{"codec_type": "video", "codec_name": "vp8", "width": 64, "height": 48,
            "r_frame_rate": "10/1", "nb_read_packets": "10", "tags": {"alpha_mode": "1"}}], "format": {"duration": "1"}}"#;
        let clip = parse(text);
        assert_eq!(clip["alpha"], true);
        assert_eq!(clip["codec"], "vp8");
        assert_eq!(parse(VIDEO_ONLY)["alpha"], false);
        assert_eq!(clip["pixelAlpha"], false);
        let prores = r#"{"streams": [{"codec_type": "video", "codec_name": "prores", "pix_fmt": "yuva444p10le", "width": 64, "height": 48,
            "r_frame_rate": "10/1", "nb_read_packets": "10"}], "format": {"duration": "1"}}"#;
        assert_eq!(parse(prores)["pixelAlpha"], true);
        assert_eq!(parse(prores)["alpha"], false);
        for format in [
            "yuva420p",
            "gbrap10le",
            "ya8",
            "ayuv64le",
            "vuya",
            "rgba",
            "bgra64le",
        ] {
            assert!(pixel_format_has_alpha(format), "{format}");
        }
        for format in ["yuv420p", "gbrp", "gray", "nv12", "rgb24", "yuyv422"] {
            assert!(!pixel_format_has_alpha(format), "{format}");
        }
        assert_eq!(alpha_decoder(true, "vp8"), AlphaDecoder::Explicit("libvpx"));
        assert_eq!(
            alpha_decoder(true, "vp9"),
            AlphaDecoder::Explicit("libvpx-vp9")
        );
        assert_eq!(alpha_decoder(true, "prores"), AlphaDecoder::Default);
        assert_eq!(alpha_decoder(true, "hevc"), AlphaDecoder::Default);
        assert_eq!(alpha_decoder(false, "vp8"), AlphaDecoder::None);
    }

    #[test]
    fn alpha_textures_put_y_and_a_side_by_side_and_chroma_left() {
        let decoder = Decoder::new(
            String::new(),
            4,
            2,
            10.0,
            AlphaDecoder::Explicit("libvpx"),
            ffmpeg_pipe_opener(),
        );
        // Y 1..8, U 20..21, V 30..31, A 40..47 (2x1 chroma).
        let mut data: Vec<u8> = (1..=8).collect();
        data.extend([20, 21, 30, 31]);
        data.extend(40..48);
        let textures: Vec<_> = decoder
            .textures(&data)
            .into_iter()
            .map(|(w, h, p)| (w, h, p.into_owned()))
            .collect();
        assert_eq!(
            textures[0],
            (
                8,
                2,
                vec![1, 2, 3, 4, 40, 41, 42, 43, 5, 6, 7, 8, 44, 45, 46, 47]
            )
        );
        assert_eq!(textures[1], (4, 1, vec![20, 21, 0, 0]));
        assert_eq!(textures[2], (4, 1, vec![30, 31, 0, 0]));
        let plain = Decoder::new(
            String::new(),
            4,
            2,
            10.0,
            AlphaDecoder::None,
            ffmpeg_pipe_opener(),
        );
        let plain_textures = plain.textures(&data[..12]);
        assert!(matches!(plain_textures[0].2, std::borrow::Cow::Borrowed(_)));
        assert_eq!(
            (
                plain_textures[0].0,
                plain_textures[0].1,
                plain_textures[0].2.to_vec()
            ),
            (4, 2, (1..=8).collect::<Vec<u8>>())
        );
    }

    #[test]
    fn flipped_plane_textures_matches_plane_textures_row_reversal_for_opaque_and_alpha() {
        for (w, h, alpha) in [(4, 2, false), (4, 2, true), (5, 3, false), (5, 3, true)] {
            let total: usize = frame_planes(w, h, alpha)
                .iter()
                .map(|(pw, ph)| pw * ph)
                .sum();
            let data: Vec<u8> = (0..total).map(|i| ((i * 37 + 11) % 251) as u8).collect();
            let expected: Vec<(usize, usize, Vec<u8>)> = plane_textures(w, h, alpha, &data)
                .into_iter()
                .map(|(pw, ph, plane)| {
                    let mut flipped = Vec::with_capacity(plane.len());
                    for row in plane.chunks_exact(pw).rev() {
                        flipped.extend_from_slice(row);
                    }
                    (pw, ph, flipped)
                })
                .collect();
            let actual = flipped_plane_textures(w, h, alpha, &data);
            assert_eq!(
                actual.as_slice(),
                expected.as_slice(),
                "{w}x{h} alpha={alpha}"
            );
        }
    }

    #[test]
    fn background_decoder_reuses_pooled_buffers_handles_seek_and_does_not_block_global_map() {
        use std::collections::HashSet;
        use std::sync::atomic::AtomicUsize;

        struct SyntheticPipe {
            cursor: i64,
            limit: i64,
            gate: Option<Arc<(Mutex<bool>, Condvar)>>,
        }
        impl VideoPipe for SyntheticPipe {
            fn read_frame(&mut self, buf: &mut [u8]) -> bool {
                if let Some(gate) = &self.gate {
                    let (m, cv) = &**gate;
                    let mut open = m.lock().unwrap();
                    while !*open {
                        open = cv.wait(open).unwrap();
                    }
                }
                if self.cursor >= self.limit {
                    return false;
                }
                buf.fill((self.cursor & 0xff) as u8);
                self.cursor += 1;
                true
            }
        }

        let opens = Arc::new(AtomicUsize::new(0));
        let opens_clone = opens.clone();
        let opener: PipeOpener = Arc::new(move |_, start, _, _, _, _| {
            opens_clone.fetch_add(1, Ordering::Relaxed);
            Ok(Box::new(SyntheticPipe {
                cursor: start.max(0),
                limit: 30,
                gate: None,
            }))
        });

        let decoder = Arc::new(Decoder::new(
            "synthetic.webm".into(),
            16,
            16,
            30.0,
            AlphaDecoder::Default,
            opener,
        ));

        // Negative frame indices return Ok(None) immediately without spawning or livelocking.
        assert!(decoder.frame(-1).unwrap().is_none());
        assert_eq!(opens.load(Ordering::Relaxed), 0);

        // Stream 24 sequential frames and verify raw buffer pointers stay within the bounded pool
        // (no per-frame heap allocation once warmed).
        let mut seen_ptrs = HashSet::new();
        for n in 0..24i64 {
            let buf = decoder.frame(n).unwrap().expect("expected frame");
            assert_eq!(buf[0], n as u8);
            seen_ptrs.insert(buf.as_ptr() as usize);
            decoder.recycle_buffer(buf);
        }
        assert!(
            seen_ptrs.len() <= VIDEO_BUFFER_POOL_CAP,
            "buffer pool should reuse allocations across frames, saw {} distinct pointers",
            seen_ptrs.len()
        );
        assert_eq!(opens.load(Ordering::Relaxed), 1);

        // Backward seek restarts the pipe at the requested frame cleanly.
        let sought = decoder.frame(5).unwrap().expect("expected sought frame");
        assert_eq!(sought[0], 5);
        decoder.recycle_buffer(sought);
        assert_eq!(opens.load(Ordering::Relaxed), 2);

        // Past EOF returns Ok(None).
        assert!(decoder.frame(30).unwrap().is_none());
        decoder.shutdown();

        // Spurious condvar wakeup while `opener` is still running must NOT cancel and respawn.
        let open_started = Arc::new((Mutex::new(false), Condvar::new()));
        let open_release = Arc::new((Mutex::new(false), Condvar::new()));
        let open_started_bg = open_started.clone();
        let open_release_bg = open_release.clone();
        let slow_open_count = Arc::new(AtomicUsize::new(0));
        let slow_open_count_bg = slow_open_count.clone();
        let slow_open_fn: PipeOpener = Arc::new(move |_, start, _, _, _, _| {
            slow_open_count_bg.fetch_add(1, Ordering::Relaxed);
            {
                let (m, cv) = &*open_started_bg;
                *m.lock().unwrap() = true;
                cv.notify_all();
            }
            {
                let (m, cv) = &*open_release_bg;
                let mut ok = m.lock().unwrap();
                while !*ok {
                    ok = cv.wait(ok).unwrap();
                }
            }
            Ok(Box::new(SyntheticPipe {
                cursor: start.max(0),
                limit: 5,
                gate: None,
            }))
        });
        let slow_open_dec = Arc::new(Decoder::new(
            "slow_open.webm".into(),
            8,
            8,
            30.0,
            AlphaDecoder::None,
            slow_open_fn,
        ));
        let dec_for_thread = slow_open_dec.clone();
        let wait_thread = std::thread::spawn(move || dec_for_thread.frame(0));
        {
            let (m, cv) = &*open_started;
            let mut started = m.lock().unwrap();
            while !*started {
                started = cv.wait(started).unwrap();
            }
        }
        // Trigger spurious wakeups on `cv` while `opener` is blocked.
        for _ in 0..5 {
            slow_open_dec.inner.cv.notify_all();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        {
            let (m, cv) = &*open_release;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
        let first_buf = wait_thread
            .join()
            .unwrap()
            .unwrap()
            .expect("expected frame 0");
        assert_eq!(first_buf[0], 0);
        assert_eq!(
            slow_open_count.load(Ordering::Relaxed),
            1,
            "spurious wakeups during pipe open must not cancel and respawn the opener"
        );
        slow_open_dec.shutdown();

        // Concurrency test: while Decoder A is blocked in its background reader, global `decoders()`
        // map lock is completely uncontended so Decoder B can be inserted, looked up, and closed.
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let gate_clone = gate.clone();
        let slow_opener: PipeOpener = Arc::new(move |_, start, _, _, _, _| {
            Ok(Box::new(SyntheticPipe {
                cursor: start.max(0),
                limit: 5,
                gate: Some(gate_clone.clone()),
            }))
        });
        let slow_id = 900_001;
        let fast_id = 900_002;
        decoders().lock().unwrap().insert(
            slow_id,
            Arc::new(Decoder::new(
                "slow.webm".into(),
                8,
                8,
                30.0,
                AlphaDecoder::None,
                slow_opener,
            )),
        );
        let slow_arc = decoders().lock().unwrap().get(&slow_id).unwrap().clone();
        let slow_thread = std::thread::spawn(move || slow_arc.frame(0));
        // Give the slow reader a moment to block on the gate.
        std::thread::sleep(std::time::Duration::from_millis(20));

        // Global map lock must be immediately acquirable while slow_thread is waiting!
        let t0 = std::time::Instant::now();
        {
            let mut map = decoders().lock().unwrap();
            map.insert(
                fast_id,
                Arc::new(Decoder::new(
                    "fast.webm".into(),
                    8,
                    8,
                    30.0,
                    AlphaDecoder::None,
                    ffmpeg_pipe_opener(),
                )),
            );
        }
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(50),
            "global DECODERS map was blocked by another decoder's read"
        );
        close(fast_id);

        // Release gate, join slow thread, and clean up.
        {
            let (m, cv) = &*gate;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
        let buf = slow_thread.join().unwrap().unwrap().unwrap();
        assert_eq!(buf[0], 0);
        close(slow_id);
    }

    #[cfg(unix)]
    #[test]
    fn shutdown_kills_and_reaps_blocked_child_process_with_no_zombies() {
        let child_pid = Arc::new(AtomicU64::new(0));
        let pid_out = child_pid.clone();
        // Spawn a real subprocess (`sleep 60`) with stdout piped so `read_exact` blocks until
        // `Decoder::shutdown` kills and reaps the child.
        let opener: PipeOpener = Arc::new(move |_, _, _, _, generation, active_child| {
            let mut child = Command::new("sleep")
                .arg("60")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            pid_out.store(u64::from(child.id()), Ordering::SeqCst);
            let stdout = child.stdout.take().context("no stdout")?;
            *active_child.lock().unwrap() = Some((generation, child));
            Ok(Box::new(FfmpegPipe { stdout }))
        });

        let decoder = Arc::new(Decoder::new(
            "blocked".into(),
            8,
            8,
            30.0,
            AlphaDecoder::None,
            opener,
        ));
        let bg = decoder.clone();
        let reader = std::thread::spawn(move || bg.frame(0));
        // Wait briefly for `sleep 60` to spawn and block in `read_exact`.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while child_pid.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let pid = child_pid.load(Ordering::SeqCst);
        assert_ne!(pid, 0, "expected child process to spawn");

        let t0 = std::time::Instant::now();
        decoder.shutdown();
        let res = reader.join().unwrap().unwrap();
        assert!(res.is_none());
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(2),
            "shutdown hung waiting on blocked child process"
        );
        // Verify the child was reaped (not left as a zombie in /proc/<pid>/stat on Linux).
        #[cfg(target_os = "linux")]
        {
            let proc_stat = format!("/proc/{pid}/stat");
            assert!(
                !std::path::Path::new(&proc_stat).exists(),
                "child process {pid} was not reaped cleanly"
            );
        }
    }

    #[test]
    fn a_clip_without_a_video_stream_is_an_error() {
        let text = r#"{"streams": [{"codec_type": "audio", "channels": 2, "sample_rate": "48000"}], "format": {}}"#;
        let error =
            clip_properties("sound.webm", &serde_json::from_str(text).unwrap()).unwrap_err();
        assert!(error.to_string().contains("has no video stream"), "{error}");
    }
}

/// A video's audio track decoded by ffmpeg into interleaved floats at the track's rate and
/// channel count, read by the mixer as a streamed clip's data (see [`AudioStream::provide`]). The
/// player keeps it in step with its pictures: it plays or stays silent, starts again at a time
/// (start after a seek or loop), and at a playback speed above 1 skips what the faster pictures
/// leave behind, so the sound keeps its pitch (measured: tests/projects/videoaudio).
pub struct AudioStream {
    path: String,
    track: usize,
    channels: usize,
    rate: u32,
    state: Mutex<AudioState>,
}

#[derive(Default)]
struct AudioState {
    playing: bool,
    speed: f64,
    /// Decoded samples not read yet, shared with the reading thread of `generation`.
    queue: Arc<Mutex<VecDeque<f32>>>,
    process: Option<Child>,
    /// Bumped at each restart, so an earlier reading thread stops adding to the queue.
    generation: Arc<AtomicU64>,
    /// Samples a speed above 1 still has to skip.
    skip: f64,
    /// Fractional frame phase in `[0.0, 1.0)` for slow-motion linear resampling (`0 < speed < 1`).
    resample_frac: f64,
    /// Last consumed source frame for allocation-free linear interpolation (up to 8 channels).
    prev_frame: [f32; 8],
    /// Whether `prev_frame` has been seeded from the decoded stream.
    has_prev_frame: bool,
    /// The track time (in frames) of the next frame given out: where decoding started plus the
    /// decoded frames given out or skipped since (silence for frames not decoded yet does not
    /// count).
    position: f64,
    /// Frames of silence to give before the next decoded frame: the sound waits for pictures that
    /// fell behind it.
    hold: f64,
}

/// At most this many seconds are decoded ahead.
const AUDIO_AHEAD_SECONDS: f64 = 2.0;
/// How far the sound may be from the pictures, beyond the chunk the mixer reads ahead, before it
/// starts again at their time.
const AUDIO_DRIFT_SECONDS: f64 = 0.2;
/// The furthest the sound waits for pictures behind it; further ahead it starts again.
const AUDIO_HOLD_SECONDS: f64 = 1.0;

#[derive(Debug, PartialEq)]
enum Drift {
    InStep,
    Hold(f64),
    Restart,
}

/// A decoder process of a track from `time` and the thread moving its output into `queue`.
fn spawn_decoder(
    path: &str,
    track: usize,
    channels: usize,
    rate: u32,
    time: f64,
    queue: Arc<Mutex<VecDeque<f32>>>,
    generation: Arc<AtomicU64>,
    mine: u64,
) -> Result<Child> {
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-ss", &format!("{:.6}", time.max(0.0)), "-i", path])
        .args(["-vn", "-map", &format!("0:a:{track}"), "-f", "f32le"])
        .args(["-ac", &channels.to_string(), "-ar", &rate.to_string(), "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Unbound plays a video's sound through ffmpeg; `ffmpeg` could not be run (is ffmpeg installed?)")?;
    let mut stdout = child.stdout.take().context("no ffmpeg output")?;
    let mut stderr = child.stderr.take().context("no ffmpeg error output")?;
    let limit = (AUDIO_AHEAD_SECONDS * rate as f64) as usize * channels;
    let name = path.to_string();
    // ffmpeg's errors are read as they come (a full pipe would stop its output); a track it could
    // not decode plays as silence, and the first lines say why once, when its output ends.
    let errors = Arc::new(Mutex::new(String::new()));
    let collected = errors.clone();
    let error_reader = std::thread::spawn(move || {
        let mut text = String::new();
        let mut buffer = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut buffer) {
            if n == 0 {
                break;
            }
            if text.len() < 2048 {
                text.push_str(&String::from_utf8_lossy(&buffer[..n]));
            }
        }
        *collected.lock().unwrap() = text;
    });
    std::thread::spawn(move || {
        let mut bytes = vec![0u8; 4096];
        let mut carry = Vec::<u8>::new();
        loop {
            if generation.load(Ordering::SeqCst) != mine {
                return;
            }
            if queue.lock().unwrap().len() >= limit {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }
            let n = match stdout.read(&mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            carry.extend_from_slice(&bytes[..n]);
            let whole = carry.len() / 4 * 4;
            let mut q = queue.lock().unwrap();
            if generation.load(Ordering::SeqCst) != mine {
                return;
            }
            q.extend(
                carry[..whole]
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            );
            drop(q);
            carry.drain(..whole);
        }
        let _ = error_reader.join();
        let message = errors.lock().unwrap().clone();
        if generation.load(Ordering::SeqCst) == mine && !message.trim().is_empty() {
            tracing::warn!(
                "the sound of video {name} could not be decoded by ffmpeg: {}",
                message.trim()
            );
        }
    });
    Ok(child)
}

impl AudioStream {
    /// Starts decoding again at `time` seconds, dropping what was decoded. The process is
    /// started and the old one stopped outside the state lock, which the mixer's thread takes.
    fn restart(&self, time: f64) -> Result<()> {
        // The stream starts over at once (an empty queue at the new time), so the mixer reads no
        // earlier sound while the new process starts.
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let (generation, mine) = {
            let mut state = self.state.lock().unwrap();
            let mine = state.generation.fetch_add(1, Ordering::SeqCst) + 1;
            state.queue = queue.clone();
            state.skip = 0.0;
            state.resample_frac = 0.0;
            state.prev_frame = [0.0; 8];
            state.has_prev_frame = false;
            state.hold = 0.0;
            state.position = time.max(0.0) * self.rate as f64;
            (state.generation.clone(), mine)
        };
        let child = spawn_decoder(
            &self.path,
            self.track,
            self.channels,
            self.rate,
            time,
            queue.clone(),
            generation,
            mine,
        )?;
        let old = {
            let mut state = self.state.lock().unwrap();
            if state.generation.load(Ordering::SeqCst) != mine {
                // A later restart took over meanwhile: this process is not needed.
                Some(child)
            } else {
                state.process.replace(child)
            }
        };
        if let Some(mut old) = old {
            let _ = old.kill();
            let _ = old.wait();
        }
        Ok(())
    }

    /// Drains up to `out.len() / channels` interleaved frames from `state.queue` into `out`,
    /// advancing `state.position`, linearly resampling without allocations when `0 < speed < 1`,
    /// and skipping extra decoded frames when `state.speed > 1.0`.
    fn drain_frames(&self, state: &mut AudioState, out: &mut [f32]) -> usize {
        let channels = self.channels.max(1);
        if state.speed > 0.0 && state.speed < 1.0 {
            let max_frames = out.len() / channels;
            let mut queue = state.queue.lock().unwrap();
            let mut written = 0usize;
            if !state.has_prev_frame {
                if queue.len() < channels {
                    return 0;
                }
                for c in 0..channels {
                    let s = queue.pop_front().unwrap_or(0.0);
                    if c < state.prev_frame.len() {
                        state.prev_frame[c] = s;
                    }
                }
                state.has_prev_frame = true;
                state.resample_frac = 0.0;
                state.position += 1.0;
            }
            while written < max_frames {
                while state.resample_frac >= 1.0 {
                    if queue.len() < channels {
                        return written;
                    }
                    for c in 0..channels {
                        let s = queue.pop_front().unwrap_or(0.0);
                        if c < state.prev_frame.len() {
                            state.prev_frame[c] = s;
                        }
                    }
                    state.resample_frac -= 1.0;
                    state.position += 1.0;
                }
                let t = state.resample_frac as f32;
                let base = written * channels;
                let has_next = queue.len() >= channels;
                for c in 0..channels {
                    let a = if c < state.prev_frame.len() {
                        state.prev_frame[c]
                    } else {
                        0.0
                    };
                    let b = if has_next {
                        queue.get(c).copied().unwrap_or(a)
                    } else {
                        a
                    };
                    out[base + c] = a + (b - a) * t;
                }
                state.resample_frac += state.speed;
                written += 1;
            }
            return written;
        }
        state.has_prev_frame = false;
        state.resample_frac = 0.0;
        let taken = {
            let mut queue = state.queue.lock().unwrap();
            let n = out.len().min(queue.len()) / channels * channels;
            for (slot, sample) in out[..n].iter_mut().zip(queue.drain(..n)) {
                *slot = sample;
            }
            n / channels
        };
        state.position += taken as f64;
        if state.speed > 1.0 && taken > 0 {
            state.skip += (state.speed - 1.0) * taken as f64;
            let whole = state.skip.floor() as usize;
            let dropped = {
                let mut queue = state.queue.lock().unwrap();
                let samples = (whole * channels).min(queue.len()) / channels * channels;
                queue.drain(..samples);
                samples / channels
            };
            state.skip -= dropped as f64;
            state.position += dropped as f64;
        }
        taken
    }

    /// Fills `out` (interleaved frames) for the mixer: silence while not playing, before the
    /// decoder has caught up or while the player changes the stream; at a speed above 1 the
    /// frames the pictures skip are dropped after.
    pub fn provide(&self, out: &mut [f32]) {
        out.fill(0.0);
        let Ok(mut state) = self.state.try_lock() else {
            return;
        };
        if !state.playing {
            return;
        }
        let channels = self.channels.max(1);
        let mut out = out;
        if state.hold >= 1.0 {
            let frames = (out.len() / channels).min(state.hold as usize);
            state.hold -= frames as f64;
            out = &mut out[frames * channels..];
        }
        self.drain_frames(&mut state, out);
    }

    /// Pulls up to `out.len() / channels` already-decoded interleaved frames without zero-padding
    /// when decoding has not caught up yet (used by `VideoAudioOutputMode.APIOnly`, both for
    /// pre-buffering after `Prepare()` and while playing). Returns the number of frames written.
    pub fn pull(&self, out: &mut [f32]) -> usize {
        let Ok(mut state) = self.state.try_lock() else {
            return 0;
        };
        if out.len() < self.channels.max(1) {
            return 0;
        }
        self.drain_frames(&mut state, out)
    }

    /// How the sound given out stands against the pictures at `time` (seconds): more than
    /// [`AUDIO_DRIFT_SECONDS`] behind them, or more than the chunk the mixer reads ahead at this
    /// speed plus [`AUDIO_HOLD_SECONDS`] ahead, it starts again at their time; ahead by more than
    /// the chunk plus [`AUDIO_DRIFT_SECONDS`] but less, it waits for them (pictures that fell
    /// behind in a hitch); otherwise it is in step.
    fn drift(&self, state: &AudioState, time: f64) -> Drift {
        let ahead =
            state.speed.max(1.0) * crate::audio::mixer::STREAM_CHUNK as f64 / self.rate as f64;
        let d = state.position / self.rate as f64 - time;
        // The chunk read ahead only ever puts the sound further ahead: behind needs no allowance.
        if d < -AUDIO_DRIFT_SECONDS || d > ahead + AUDIO_HOLD_SECONDS {
            Drift::Restart
        } else if d > ahead + AUDIO_DRIFT_SECONDS {
            Drift::Hold((d - ahead) * self.rate as f64)
        } else {
            Drift::InStep
        }
    }

    /// The player's state: playing or not, its speed, a time to start decoding again at (a seek or
    /// loop), and the pictures' time, which starts decoding again there when the sound has drifted
    /// from it ([`Self::drift`]).
    pub fn control(
        &self,
        playing: Option<bool>,
        speed: Option<f64>,
        restart: Option<f64>,
        sync: Option<f64>,
    ) -> Result<()> {
        let again = match (restart, sync) {
            (Some(time), _) => Some(time),
            (None, Some(time)) => {
                let mut state = self.state.lock().unwrap();
                match self.drift(&state, time) {
                    Drift::Restart => Some(time),
                    Drift::Hold(frames) => {
                        state.hold = state.hold.max(frames);
                        None
                    }
                    Drift::InStep => None,
                }
            }
            _ => None,
        };
        if let Some(time) = again {
            self.restart(time)?;
        }
        let mut state = self.state.lock().unwrap();
        if let Some(playing) = playing {
            state.playing = playing;
        }
        if let Some(speed) = speed {
            state.speed = speed;
        }
        Ok(())
    }
}

impl Drop for AudioStream {
    fn drop(&mut self) {
        let state = match self.state.get_mut() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        state.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(mut child) = state.process.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn audio_streams() -> &'static Mutex<HashMap<u64, Arc<AudioStream>>> {
    static STREAMS: OnceLock<Mutex<HashMap<u64, Arc<AudioStream>>>> = OnceLock::new();
    STREAMS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A decoder of track `track` of a video for the mixer's streamed clip; its id and the clip's
/// data source.
pub fn audio_open(path: &str, track: usize, channels: usize, rate: u32) -> (u64, Arc<AudioStream>) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let stream = Arc::new(AudioStream {
        path: path.to_string(),
        track,
        channels: channels.max(1),
        rate: rate.max(1),
        state: Mutex::new(AudioState {
            speed: 1.0,
            ..AudioState::default()
        }),
    });
    audio_streams().lock().unwrap().insert(id, stream.clone());
    (id, stream)
}

pub fn audio_control(
    id: u64,
    playing: Option<bool>,
    speed: Option<f64>,
    restart: Option<f64>,
    sync: Option<f64>,
) -> Result<()> {
    let stream = audio_streams()
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .context("no such video audio stream")?;
    stream.control(playing, speed, restart, sync)
}

pub fn audio_pull(id: u64, out: &mut [f32]) -> usize {
    let stream = {
        let streams = audio_streams().lock().unwrap();
        streams.get(&id).cloned()
    };
    match stream {
        Some(stream) => stream.pull(out),
        None => 0,
    }
}

pub fn audio_close(id: u64) {
    audio_streams().lock().unwrap().remove(&id);
}

#[cfg(test)]
mod probe_thread_tests {
    use super::*;

    #[test]
    fn a_started_probe_answers_once_then_is_forgotten() {
        let id = probe_start("/no/such/video.webm");
        let mut answer = None;
        for _ in 0..500 {
            if let Some(done) = probe_poll(id) {
                answer = Some(done);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(answer.expect("the probe answers").is_err());
        assert!(probe_poll(id).is_none());
        let other = probe_start("/no/such/other.webm");
        probe_forget(other);
        assert!(probe_poll(other).is_none());
    }
}

#[cfg(test)]
mod audio_stream_tests {
    use super::*;

    fn stream(samples: &[f32], playing: bool, speed: f64, rate: u32) -> AudioStream {
        let state = AudioState {
            playing,
            speed,
            ..AudioState::default()
        };
        state.queue.lock().unwrap().extend(samples.iter().copied());
        AudioStream {
            path: String::new(),
            track: 0,
            channels: 2,
            rate,
            state: Mutex::new(state),
        }
    }

    #[test]
    fn a_playing_stream_counts_only_the_frames_it_had() {
        let samples: Vec<f32> = (1..=8).map(|v| v as f32).collect();
        let s = stream(&samples, true, 1.0, 10);
        let mut out = [0.0; 6];
        s.provide(&mut out);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        // Past what was decoded: silence, which is not track time.
        s.provide(&mut out);
        assert_eq!(out, [7.0, 8.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(s.state.lock().unwrap().position, 4.0);
    }

    #[test]
    fn a_held_stream_gives_silence_first_without_counting_it() {
        let samples: Vec<f32> = (1..=8).map(|v| v as f32).collect();
        let s = stream(&samples, true, 1.0, 10);
        s.state.lock().unwrap().hold = 2.0;
        let mut out = [0.0; 6];
        s.provide(&mut out);
        assert_eq!(out, [0.0, 0.0, 0.0, 0.0, 1.0, 2.0]);
        assert_eq!(s.state.lock().unwrap().position, 1.0);
        assert_eq!(s.state.lock().unwrap().hold, 0.0);
    }

    #[test]
    fn a_restart_drops_the_earlier_sound_before_its_decoder_starts() {
        let s = stream(&[1.0, 2.0, 3.0, 4.0], true, 1.0, 10);
        s.state.lock().unwrap().hold = 3.0;
        // The decoder may not start here (no file); the stream has started over regardless. (This
        // covers the reset only: that it happens before the process starts is the code's order.)
        let _ = s.restart(2.0);
        let state = s.state.lock().unwrap();
        assert_eq!(state.queue.lock().unwrap().len(), 0);
        assert_eq!(state.position, 20.0);
        assert_eq!(state.hold, 0.0);
    }

    #[test]
    fn sound_behind_the_pictures_beyond_the_allowance_starts_again() {
        let s = stream(&[], true, 1.0, 48000);
        let mut state = s.state.lock().unwrap();
        state.position = 48000.0;
        // 0.25 s behind the pictures: no read-ahead allowance on that side.
        assert_eq!(s.drift(&state, 1.25), Drift::Restart);
        assert_eq!(s.drift(&state, 1.15), Drift::InStep);
        state.position = 0.0;
    }

    #[test]
    fn a_paused_stream_is_silent_and_keeps_its_place() {
        let s = stream(&[1.0, 2.0, 3.0, 4.0], false, 1.0, 10);
        let mut out = [9.0; 4];
        s.provide(&mut out);
        assert_eq!(out, [0.0; 4]);
        assert_eq!(s.state.lock().unwrap().queue.lock().unwrap().len(), 4);
        assert_eq!(s.state.lock().unwrap().position, 0.0);
    }

    #[test]
    fn at_double_speed_the_frames_after_each_read_are_skipped() {
        // Two-channel frames 1..=8: a read of two frames gives frames 1-2 and skips 3-4.
        let samples: Vec<f32> = (1..=8).flat_map(|f| [f as f32, -(f as f32)]).collect();
        let s = stream(&samples, true, 2.0, 10);
        let mut out = [0.0; 4];
        s.provide(&mut out);
        assert_eq!(out, [1.0, -1.0, 2.0, -2.0]);
        s.provide(&mut out);
        assert_eq!(out, [5.0, -5.0, 6.0, -6.0]);
        assert_eq!(s.state.lock().unwrap().position, 8.0);
    }

    #[test]
    fn a_chunk_read_ahead_is_not_drift_at_low_rates_or_high_speeds() {
        let chunk = crate::audio::mixer::STREAM_CHUNK as f64;
        // 16 kHz at speed 1: a chunk read is 0.256 s ahead of pictures that just started.
        let s = stream(&[], true, 1.0, 16000);
        let mut state = s.state.lock().unwrap();
        state.position = chunk;
        assert_eq!(s.drift(&state, 0.016), Drift::InStep);
        // Pictures 0.5 s ahead of the sound: it starts again at their time.
        assert_eq!(s.drift(&state, 0.256 + 0.5), Drift::Restart);
        // Pictures 0.3 s behind the sound (beyond the chunk): it waits for them.
        assert!(
            matches!(s.drift(&state, -0.3), Drift::Hold(f) if (f - 0.3 * 16000.0).abs() < 1e-6)
        );
        // More than a second behind: it starts again.
        assert_eq!(s.drift(&state, -1.5), Drift::Restart);
        drop(state);
        // 48 kHz at speed 3: a read and its skip are 0.256 s ahead.
        let s3 = stream(&[], true, 3.0, 48000);
        let mut state = s3.state.lock().unwrap();
        state.position = 3.0 * chunk;
        assert_eq!(s3.drift(&state, 0.0), Drift::InStep);
        assert_eq!(s3.drift(&state, 0.256 + 0.5), Drift::Restart);
    }

    #[test]
    fn pull_returns_only_available_frames_without_zero_padding() {
        let samples: Vec<f32> = (1..=8).map(|v| v as f32).collect();
        let s = stream(&samples, true, 1.0, 10);
        let mut out = [99.0; 6];
        assert_eq!(s.pull(&mut out), 3);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        out.fill(99.0);
        assert_eq!(s.pull(&mut out), 1);
        assert_eq!(out, [7.0, 8.0, 99.0, 99.0, 99.0, 99.0]);
        assert_eq!(s.pull(&mut out), 0);
        assert_eq!(s.state.lock().unwrap().position, 4.0);
    }

    #[test]
    fn pull_prebuffers_and_respects_double_speed() {
        let samples: Vec<f32> = (1..=8).flat_map(|f| [f as f32, -(f as f32)]).collect();
        // Pre-buffering pulls decoded frames even before playback starts.
        let pre = stream(&samples, false, 1.0, 10);
        let mut out = [0.0; 4];
        assert_eq!(pre.pull(&mut out), 2);
        assert_eq!(out, [1.0, -1.0, 2.0, -2.0]);

        let fast = stream(&samples, true, 2.0, 10);
        assert_eq!(fast.pull(&mut out), 2);
        assert_eq!(out, [1.0, -1.0, 2.0, -2.0]);
        assert_eq!(fast.pull(&mut out), 2);
        assert_eq!(out, [5.0, -5.0, 6.0, -6.0]);
        assert_eq!(fast.state.lock().unwrap().position, 8.0);
    }

    #[test]
    fn at_half_speed_audio_resamples_linearly_and_tracks_position() {
        // Stereo frames: (0, 0), (2, -2), (4, -4), (6, -6).
        let samples = [0.0, 0.0, 2.0, -2.0, 4.0, -4.0, 6.0, -6.0];
        let slow = stream(&samples, true, 0.5, 10);
        let mut out = [0.0; 10];
        slow.provide(&mut out);
        // At 0.5x speed: t = 0.0 -> (0,0), t = 0.5 -> (1,-1), t = 1.0 -> (2,-2), t = 1.5 -> (3,-3), t = 2.0 -> (4,-4).
        assert_eq!(out, [0.0, 0.0, 1.0, -1.0, 2.0, -2.0, 3.0, -3.0, 4.0, -4.0]);
        assert_eq!(slow.state.lock().unwrap().position, 3.0);
    }
}
