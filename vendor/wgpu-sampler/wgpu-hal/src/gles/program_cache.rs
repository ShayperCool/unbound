//! Unbound: persistent on-disk OpenGL / OpenGL ES program binary cache (`glProgramBinary` /
//! `glGetProgramBinary`) isolated by driver identity (`GL_VENDOR`, `GL_RENDERER`, `GL_VERSION`,
//! `GL_SHADING_LANGUAGE_VERSION`, ES/Desktop mode, architecture, and cache format version).
//!
//! Writes happen asynchronously on a single bounded background worker thread using atomic
//! temp-file rename so shader compilation on the GL thread never stalls on flash/disk I/O,
//! while corrupt or driver-rejected entries are automatically invalidated and fall back to
//! normal GLSL compilation + linking.

use alloc::{format, string::String, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};
use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    sync::mpsc,
    time::SystemTime,
};

use parking_lot::Mutex;

const CACHE_MAGIC: [u8; 4] = *b"UGPB";
/// Bump whenever the file header layout or key framing changes.
pub const FORMAT_VERSION: u32 = 1;
const GLSL_CACHE_MAGIC: [u8; 4] = *b"UGSL";
/// Bump whenever the `.ugsl` translated-GLSL + reflection file layout or key framing changes.
pub const GLSL_FORMAT_VERSION: u32 = 1;
const HEADER_LEN: usize = 40;
/// Maximum total cache size retained on disk before oldest entries are evicted.
const MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;
/// Target size after pruning so eviction does not thrash on every write.
const PRUNE_TARGET_BYTES: u64 = 48 * 1024 * 1024;
/// Sanity cap on any single driver program binary or cached GLSL entry.
const MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;
/// Maximum pending background write requests kept in RAM.
const MAX_PENDING_WRITES: usize = 64;

/// Unbound: translated GLSL stage plus reflection metadata persisted on disk (`.ugsl`) so warm
/// runs skip Naga WGSL -> GLSL translation even when `GL_NUM_PROGRAM_BINARY_FORMATS == 0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CachedGlslStage {
    pub glsl: String,
    pub meta: super::PretranslatedGlslMeta,
}

/// Deterministic 128-bit digest for a translated GLSL + reflection cache entry.
#[allow(clippy::too_many_arguments)]
pub(super) fn compute_glsl_key(
    driver_key: &str,
    source_hash: &[u8; 16],
    stage: naga::ShaderStage,
    entry_point: &str,
    naga_options: &naga::back::glsl::Options,
    image_bounds_checked: bool,
    needs_binding_remap: bool,
) -> [u8; 16] {
    const OFFSET_A: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME_A: u64 = 0x0000_0100_0000_01b3;
    const OFFSET_B: u64 = 0x8422_2325_cbf2_9ce4;
    const PRIME_B: u64 = 0x0000_0100_0000_0163;

    let mut a = OFFSET_A;
    let mut b = OFFSET_B;
    let mut feed = |bytes: &[u8]| {
        let len = (bytes.len() as u64).to_le_bytes();
        for &byte in len.iter().chain(bytes.iter()) {
            a ^= byte as u64;
            a = a.wrapping_mul(PRIME_A);
            b = b.wrapping_mul(PRIME_B);
            b ^= byte as u64;
        }
    };

    feed(&GLSL_FORMAT_VERSION.to_le_bytes());
    feed(driver_key.as_bytes());
    feed(source_hash);
    let stage_tag: u8 = match stage {
        naga::ShaderStage::Vertex => 0,
        naga::ShaderStage::Fragment => 1,
        naga::ShaderStage::Compute => 2,
        _ => 255,
    };
    feed(&[
        stage_tag,
        u8::from(image_bounds_checked),
        u8::from(needs_binding_remap),
        u8::from(naga_options.zero_initialize_workgroup_memory),
    ]);
    feed(entry_point.as_bytes());
    match naga_options.version {
        naga::back::glsl::Version::Embedded { version, is_webgl } => {
            feed(&[1, u8::from(is_webgl)]);
            feed(&version.to_le_bytes());
        }
        naga::back::glsl::Version::Desktop(version) => {
            feed(&[0]);
            feed(&version.to_le_bytes());
        }
    }
    feed(&naga_options.writer_flags.bits().to_le_bytes());
    let mut bindings: Vec<(u32, u32, u8)> = naga_options
        .binding_map
        .iter()
        .map(|(br, &slot)| (br.group, br.binding, slot))
        .collect();
    bindings.sort_unstable();
    feed(&(bindings.len() as u32).to_le_bytes());
    for (g, bind, slot) in bindings {
        feed(&g.to_le_bytes());
        feed(&bind.to_le_bytes());
        feed(&[slot]);
    }

    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a.to_le_bytes());
    out[8..].copy_from_slice(&b.to_le_bytes());
    out
}

fn encode_glsl_payload(stage: &CachedGlslStage) -> Vec<u8> {
    let mut payload = Vec::with_capacity(stage.glsl.len() + 128);
    payload.extend_from_slice(&stage.meta.glsl_version.to_le_bytes());
    payload.extend_from_slice(&stage.meta.writer_flags.to_le_bytes());
    payload.push(u8::from(stage.meta.needs_binding_remap));
    payload.extend_from_slice(&stage.meta.clip_distance_count.to_le_bytes());
    payload.extend_from_slice(&(stage.meta.name_bindings.len() as u32).to_le_bytes());
    for (name, reg, slot) in &stage.meta.name_bindings {
        payload.push(reg.to_tag());
        payload.push(*slot);
        payload.extend_from_slice(&(name.len() as u32).to_le_bytes());
        payload.extend_from_slice(name.as_bytes());
    }
    payload.extend_from_slice(&(stage.meta.sampler_pairs.len() as u32).to_le_bytes());
    for &(tex, sam) in &stage.meta.sampler_pairs {
        payload.push(tex);
        payload.push(sam);
    }
    payload.extend_from_slice(&(stage.meta.varyings.len() as u32).to_le_bytes());
    for (loc, name) in &stage.meta.varyings {
        payload.extend_from_slice(&loc.to_le_bytes());
        payload.extend_from_slice(&(name.len() as u32).to_le_bytes());
        payload.extend_from_slice(name.as_bytes());
    }
    payload.extend_from_slice(&(stage.glsl.len() as u32).to_le_bytes());
    payload.extend_from_slice(stage.glsl.as_bytes());
    payload
}

fn decode_glsl_payload(bytes: &[u8]) -> Option<CachedGlslStage> {
    fn take<'a>(cur: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        if cur.len() < n {
            return None;
        }
        let (head, tail) = cur.split_at(n);
        *cur = tail;
        Some(head)
    }
    let mut cur = bytes;
    let take_u8 = |cur: &mut &[u8]| Some(take(cur, 1)?[0]);
    let take_u16 = |cur: &mut &[u8]| Some(u16::from_le_bytes(take(cur, 2)?.try_into().ok()?));
    let take_u32 = |cur: &mut &[u8]| Some(u32::from_le_bytes(take(cur, 4)?.try_into().ok()?));
    let take_str = |cur: &mut &[u8]| -> Option<String> {
        let len = take_u32(cur)? as usize;
        let slice = take(cur, len)?;
        core::str::from_utf8(slice).ok().map(String::from)
    };

    let glsl_version = take_u16(&mut cur)?;
    let writer_flags = take_u32(&mut cur)?;
    let needs_binding_remap = match take_u8(&mut cur)? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let clip_distance_count = take_u32(&mut cur)?;
    let nb_count = take_u32(&mut cur)? as usize;
    let mut name_bindings = Vec::with_capacity(nb_count.min(256));
    for _ in 0..nb_count {
        let reg = super::BindingRegister::from_tag(take_u8(&mut cur)?)?;
        let slot = take_u8(&mut cur)?;
        let name = take_str(&mut cur)?;
        name_bindings.push((name, reg, slot));
    }
    let sp_count = take_u32(&mut cur)? as usize;
    let mut sampler_pairs = Vec::with_capacity(sp_count.min(super::MAX_TEXTURE_SLOTS));
    for _ in 0..sp_count {
        let tex = take_u8(&mut cur)?;
        let sam = take_u8(&mut cur)?;
        if (tex as usize) >= super::MAX_TEXTURE_SLOTS {
            return None;
        }
        sampler_pairs.push((tex, sam));
    }
    let var_count = take_u32(&mut cur)? as usize;
    let mut varyings = Vec::with_capacity(var_count.min(64));
    for _ in 0..var_count {
        let loc = take_u32(&mut cur)?;
        let name = take_str(&mut cur)?;
        varyings.push((loc, name));
    }
    let glsl = take_str(&mut cur)?;
    if !cur.is_empty() || glsl.is_empty() {
        return None;
    }
    Some(CachedGlslStage {
        glsl,
        meta: super::PretranslatedGlslMeta {
            glsl_version,
            writer_flags,
            needs_binding_remap,
            clip_distance_count,
            name_bindings,
            sampler_pairs,
            varyings,
        },
    })
}

fn encode_glsl_entry(key: &[u8; 16], stage: &CachedGlslStage) -> Option<Vec<u8>> {
    let payload = encode_glsl_payload(stage);
    if payload.is_empty() || payload.len() > MAX_ENTRY_BYTES {
        return None;
    }
    let mut buf = Vec::with_capacity(HEADER_LEN + payload.len());
    buf.extend_from_slice(&GLSL_CACHE_MAGIC);
    buf.extend_from_slice(&GLSL_FORMAT_VERSION.to_le_bytes());
    buf.extend_from_slice(key);
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    let sum = checksum64(&buf[..32], &payload);
    buf.extend_from_slice(&sum.to_le_bytes());
    buf.extend_from_slice(&payload);
    Some(buf)
}

fn decode_glsl_entry(expected_key: &[u8; 16], bytes: &[u8]) -> Option<CachedGlslStage> {
    if bytes.len() < HEADER_LEN {
        return None;
    }
    if bytes[0..4] != GLSL_CACHE_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    if version != GLSL_FORMAT_VERSION {
        return None;
    }
    if &bytes[8..24] != expected_key {
        return None;
    }
    let payload_len = u32::from_le_bytes(bytes[28..32].try_into().ok()?) as usize;
    if payload_len == 0 || payload_len > MAX_ENTRY_BYTES || bytes.len() != HEADER_LEN + payload_len
    {
        return None;
    }
    let stored_sum = u64::from_le_bytes(bytes[32..40].try_into().ok()?);
    let payload = &bytes[HEADER_LEN..];
    if checksum64(&bytes[..32], payload) != stored_sum {
        return None;
    }
    decode_glsl_payload(payload)
}

/// Deterministic 128-bit dual-lane FNV-1a / FNV-1 digest with length-prefixed framing.
pub(super) fn compute_program_key(
    driver_key: &str,
    stages: &[(u32, &str)],
    varyings: &[(u32, u32, &str)],
) -> [u8; 16] {
    const OFFSET_A: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME_A: u64 = 0x0000_0100_0000_01b3;
    const OFFSET_B: u64 = 0x8422_2325_cbf2_9ce4;
    const PRIME_B: u64 = 0x0000_0100_0000_0163;

    let mut a = OFFSET_A;
    let mut b = OFFSET_B;
    let mut feed = |bytes: &[u8]| {
        let len = (bytes.len() as u64).to_le_bytes();
        for &byte in len.iter().chain(bytes.iter()) {
            a ^= byte as u64;
            a = a.wrapping_mul(PRIME_A);
            b = b.wrapping_mul(PRIME_B);
            b ^= byte as u64;
        }
    };

    feed(&FORMAT_VERSION.to_le_bytes());
    feed(driver_key.as_bytes());
    feed(&(stages.len() as u32).to_le_bytes());
    for &(target, src) in stages {
        feed(&target.to_le_bytes());
        feed(src.as_bytes());
    }
    feed(&(varyings.len() as u32).to_le_bytes());
    for &(target, loc, name) in varyings {
        feed(&target.to_le_bytes());
        feed(&loc.to_le_bytes());
        feed(name.as_bytes());
    }

    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a.to_le_bytes());
    out[8..].copy_from_slice(&b.to_le_bytes());
    out
}

fn checksum64(header_prefix: &[u8], payload: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = OFFSET;
    for &byte in header_prefix.iter().chain(payload.iter()) {
        h ^= byte as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}

fn key_to_hex(key: &[u8; 16]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(32);
    for &b in key {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn encode_entry(key: &[u8; 16], format: u32, payload: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(HEADER_LEN + payload.len());
    buf.extend_from_slice(&CACHE_MAGIC);
    buf.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    buf.extend_from_slice(key);
    buf.extend_from_slice(&format.to_le_bytes());
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    let sum = checksum64(&buf[..32], payload);
    buf.extend_from_slice(&sum.to_le_bytes());
    buf.extend_from_slice(payload);
    buf
}

fn decode_entry(expected_key: &[u8; 16], bytes: &[u8]) -> Option<glow::ProgramBinary> {
    if bytes.len() < HEADER_LEN {
        return None;
    }
    if bytes[0..4] != CACHE_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    if version != FORMAT_VERSION {
        return None;
    }
    if &bytes[8..24] != expected_key {
        return None;
    }
    let format = u32::from_le_bytes(bytes[24..28].try_into().ok()?);
    let payload_len = u32::from_le_bytes(bytes[28..32].try_into().ok()?) as usize;
    if payload_len == 0 || payload_len > MAX_ENTRY_BYTES || bytes.len() != HEADER_LEN + payload_len
    {
        return None;
    }
    let stored_sum = u64::from_le_bytes(bytes[32..40].try_into().ok()?);
    let payload = &bytes[HEADER_LEN..];
    if checksum64(&bytes[..32], payload) != stored_sum {
        return None;
    }
    Some(glow::ProgramBinary {
        format,
        buffer: payload.to_vec(),
    })
}

enum WriterMsg {
    Write {
        key: [u8; 16],
        binary: glow::ProgramBinary,
    },
    WriteGlsl {
        key: [u8; 16],
        stage: CachedGlslStage,
    },
    Flush(mpsc::SyncSender<()>),
}

/// Process-global monotonic sequence for atomic temp filenames so multiple `wgpu::Device`s in the
/// same process sharing a cache directory never collide on `.tmp.<pid>.<seq>`.
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct WriterState {
    dir: PathBuf,
    approx_bytes: u64,
    max_bytes: u64,
    prune_target: u64,
}

impl WriterState {
    fn entry_path(&self, key: &[u8; 16]) -> PathBuf {
        self.dir.join(format!("{}.ugpb", key_to_hex(key)))
    }

    fn glsl_entry_path(&self, key: &[u8; 16]) -> PathBuf {
        self.dir.join(format!("{}.ugsl", key_to_hex(key)))
    }

    fn write_bytes_atomic(&mut self, key: &[u8; 16], dst: PathBuf, encoded: &[u8]) {
        if fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self.dir.join(format!(
            "{}.tmp.{}.{seq}",
            key_to_hex(key),
            std::process::id()
        ));
        let write_ok = fs::File::create(&tmp)
            .and_then(|mut f| f.write_all(encoded))
            .and_then(|()| fs::rename(&tmp, &dst));
        if write_ok.is_err() {
            let _ = fs::remove_file(&tmp);
            return;
        }
        self.approx_bytes = self.approx_bytes.saturating_add(encoded.len() as u64);
        if self.approx_bytes > self.max_bytes {
            self.prune_oldest();
        }
    }

    fn write_entry(&mut self, key: &[u8; 16], binary: &glow::ProgramBinary) {
        if binary.buffer.is_empty() || binary.buffer.len() > MAX_ENTRY_BYTES {
            return;
        }
        let encoded = encode_entry(key, binary.format, &binary.buffer);
        let dst = self.entry_path(key);
        self.write_bytes_atomic(key, dst, &encoded);
    }

    fn write_glsl_entry(&mut self, key: &[u8; 16], stage: &CachedGlslStage) {
        let Some(encoded) = encode_glsl_entry(key, stage) else {
            return;
        };
        let dst = self.glsl_entry_path(key);
        self.write_bytes_atomic(key, dst, &encoded);
    }

    fn prune_oldest(&mut self) {
        let Ok(read_dir) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut entries: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
        let mut total = 0u64;
        let now = SystemTime::now();
        for entry in read_dir.flatten() {
            let path = entry.path();
            if !matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("ugpb" | "ugsl")
            ) {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.contains(".tmp.") {
                        if let Ok(meta) = entry.metadata() {
                            if let Ok(age) = meta
                                .modified()
                                .ok()
                                .and_then(|m| now.duration_since(m).ok())
                                .ok_or(())
                            {
                                if age.as_secs() >= 60 {
                                    let _ = fs::remove_file(&path);
                                }
                            }
                        }
                    }
                }
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    let len = meta.len();
                    let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    total = total.saturating_add(len);
                    entries.push((mtime, len, path));
                }
            }
        }
        if total <= self.max_bytes {
            self.approx_bytes = total;
            return;
        }
        entries.sort_unstable_by_key(|(mtime, _, _)| *mtime);
        for (_, len, path) in entries {
            if total <= self.prune_target {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
        self.approx_bytes = total;
    }
}

pub(super) struct ProgramBinaryCache {
    dir: PathBuf,
    tx: Mutex<Option<mpsc::SyncSender<WriterMsg>>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl ProgramBinaryCache {
    pub(super) fn open(dir: PathBuf) -> Arc<Self> {
        Self::open_with_budget(dir, MAX_CACHE_BYTES, PRUNE_TARGET_BYTES)
    }

    fn open_with_budget(dir: PathBuf, max_bytes: u64, prune_target: u64) -> Arc<Self> {
        let _ = fs::create_dir_all(&dir);
        let initial_bytes = scan_dir_bytes(&dir);
        let (tx, rx) = mpsc::sync_channel::<WriterMsg>(MAX_PENDING_WRITES);
        let writer_dir = dir.clone();
        let spawned = std::thread::Builder::new()
            .name("unbound-gl-progcache".into())
            .spawn(move || {
                let mut state = WriterState {
                    dir: writer_dir,
                    approx_bytes: initial_bytes,
                    max_bytes,
                    prune_target,
                };
                while let Ok(msg) = rx.recv() {
                    match msg {
                        WriterMsg::Write { key, binary } => state.write_entry(&key, &binary),
                        WriterMsg::WriteGlsl { key, stage } => state.write_glsl_entry(&key, &stage),
                        WriterMsg::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            });
        let (sender, worker) = match spawned {
            Ok(handle) => (Some(tx), Some(handle)),
            Err(_) => (None, None),
        };
        Arc::new(Self {
            dir,
            tx: Mutex::new(sender),
            worker: Mutex::new(worker),
        })
    }

    fn entry_path(&self, key: &[u8; 16]) -> PathBuf {
        self.dir.join(format!("{}.ugpb", key_to_hex(key)))
    }

    pub(super) fn load(&self, key: &[u8; 16]) -> Option<glow::ProgramBinary> {
        let path = self.entry_path(key);
        let bytes = fs::read(&path).ok()?;
        match decode_entry(key, &bytes) {
            Some(bin) => Some(bin),
            None => {
                let _ = fs::remove_file(&path);
                None
            }
        }
    }

    fn glsl_entry_path(&self, key: &[u8; 16]) -> PathBuf {
        self.dir.join(format!("{}.ugsl", key_to_hex(key)))
    }

    pub(super) fn load_glsl(&self, key: &[u8; 16]) -> Option<CachedGlslStage> {
        let path = self.glsl_entry_path(key);
        let bytes = fs::read(&path).ok()?;
        match decode_glsl_entry(key, &bytes) {
            Some(stage) => Some(stage),
            None => {
                let _ = fs::remove_file(&path);
                None
            }
        }
    }

    pub(super) fn store_glsl(&self, key: [u8; 16], stage: CachedGlslStage) {
        if stage.glsl.is_empty() || stage.glsl.len() > MAX_ENTRY_BYTES {
            return;
        }
        if let Some(tx) = self.tx.lock().as_ref() {
            let _ = tx.try_send(WriterMsg::WriteGlsl { key, stage });
        }
    }

    pub(super) fn invalidate(&self, key: &[u8; 16]) {
        let _ = fs::remove_file(self.entry_path(key));
    }

    pub(super) fn store(&self, key: [u8; 16], binary: glow::ProgramBinary) {
        if binary.buffer.is_empty() || binary.buffer.len() > MAX_ENTRY_BYTES {
            return;
        }
        if let Some(tx) = self.tx.lock().as_ref() {
            // Non-blocking send: if the background writer is saturated, drop the cache write
            // rather than stalling the GL render thread.
            let _ = tx.try_send(WriterMsg::Write { key, binary });
        }
    }

    pub(super) fn flush(&self) {
        let tx = self.tx.lock().clone();
        if let Some(tx) = tx {
            let (done_tx, done_rx) = mpsc::sync_channel(1);
            if tx.send(WriterMsg::Flush(done_tx)).is_ok() {
                let _ = done_rx.recv();
            }
        }
    }
}

impl Drop for ProgramBinaryCache {
    fn drop(&mut self) {
        // Drop the sender so the writer thread drains queued entries and exits cleanly.
        self.tx.lock().take();
        if let Some(handle) = self.worker.lock().take() {
            let _ = handle.join();
        }
    }
}

fn scan_dir_bytes(dir: &Path) -> u64 {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("ugpb" | "ugsl")
        ) {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cache_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unbound-gl-progcache-test-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cache_key_isolates_driver_stages_and_varyings() {
        let base = compute_program_key(
            "es=true\0vendor=A\0renderer=R1\0version=3.2\0glsl=3.20",
            &[
                (glow::VERTEX_SHADER, "void main(){}"),
                (glow::FRAGMENT_SHADER, "void main(){}"),
            ],
            &[(glow::VERTEX_SHADER, 0, "a_pos")],
        );
        let diff_driver = compute_program_key(
            "es=true\0vendor=A\0renderer=R2\0version=3.2\0glsl=3.20",
            &[
                (glow::VERTEX_SHADER, "void main(){}"),
                (glow::FRAGMENT_SHADER, "void main(){}"),
            ],
            &[(glow::VERTEX_SHADER, 0, "a_pos")],
        );
        let diff_stage = compute_program_key(
            "es=true\0vendor=A\0renderer=R1\0version=3.2\0glsl=3.20",
            &[
                (glow::VERTEX_SHADER, "void main(){}"),
                (glow::FRAGMENT_SHADER, "void main(){ discard; }"),
            ],
            &[(glow::VERTEX_SHADER, 0, "a_pos")],
        );
        let diff_varying = compute_program_key(
            "es=true\0vendor=A\0renderer=R1\0version=3.2\0glsl=3.20",
            &[
                (glow::VERTEX_SHADER, "void main(){}"),
                (glow::FRAGMENT_SHADER, "void main(){}"),
            ],
            &[(glow::VERTEX_SHADER, 1, "a_pos")],
        );
        assert_ne!(base, diff_driver);
        assert_ne!(base, diff_stage);
        assert_ne!(base, diff_varying);
    }

    #[test]
    fn roundtrip_corrupt_rejection_invalidation_and_budget_eviction() {
        let dir = temp_cache_dir("roundtrip");
        let cache = ProgramBinaryCache::open_with_budget(dir.clone(), 1024, 512);

        let key = compute_program_key("drv", &[(glow::VERTEX_SHADER, "vs")], &[]);
        assert!(cache.load(&key).is_none());

        // Empty binaries are skipped.
        cache.store(
            key,
            glow::ProgramBinary {
                format: 0x8740,
                buffer: Vec::new(),
            },
        );
        cache.flush();
        assert!(cache.load(&key).is_none());

        // Valid binary round-trips cleanly.
        let payload = vec![0x5Au8; 128];
        cache.store(
            key,
            glow::ProgramBinary {
                format: 0x8740,
                buffer: payload.clone(),
            },
        );
        cache.flush();
        let loaded = cache.load(&key).expect("cached binary must load");
        assert_eq!(loaded.format, 0x8740);
        assert_eq!(loaded.buffer, payload);

        // Corrupt payload is rejected and auto-deleted.
        let entry_path = cache.entry_path(&key);
        let mut raw = fs::read(&entry_path).unwrap();
        raw[HEADER_LEN + 3] ^= 0xFF;
        fs::write(&entry_path, &raw).unwrap();
        assert!(cache.load(&key).is_none());
        assert!(
            !entry_path.exists(),
            "corrupt cache file should be deleted on load"
        );

        // Explicit invalidation removes a valid cached entry (simulating driver rejection).
        cache.store(
            key,
            glow::ProgramBinary {
                format: 0x8740,
                buffer: payload.clone(),
            },
        );
        cache.flush();
        assert!(cache.load(&key).is_some());
        cache.invalidate(&key);
        assert!(cache.load(&key).is_none());

        // Budget eviction trims disk usage back down once total exceeds max_bytes.
        for i in 0u32..8 {
            let k = compute_program_key("drv", &[(glow::VERTEX_SHADER, &format!("vs_{i}"))], &[]);
            cache.store(
                k,
                glow::ProgramBinary {
                    format: 0x8740,
                    buffer: vec![i as u8; 200],
                },
            );
        }
        cache.flush();
        let final_bytes = scan_dir_bytes(&dir);
        assert!(
            final_bytes <= 1024,
            "cache should prune within budget, got {final_bytes} bytes"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn glsl_cache_key_isolation_roundtrip_and_corrupt_rejection() {
        let dir = temp_cache_dir("glsl-roundtrip");
        let cache = ProgramBinaryCache::open_with_budget(dir.clone(), 16 * 1024, 8 * 1024);

        let mut opts_a = naga::back::glsl::Options {
            version: naga::back::glsl::Version::Embedded {
                version: 300,
                is_webgl: false,
            },
            writer_flags: naga::back::glsl::WriterFlags::ADJUST_COORDINATE_SPACE
                | naga::back::glsl::WriterFlags::FORCE_POINT_SIZE,
            binding_map: Default::default(),
            zero_initialize_workgroup_memory: true,
        };
        opts_a.binding_map.insert(
            naga::ResourceBinding {
                group: 0,
                binding: 0,
            },
            0,
        );
        let mut opts_b = opts_a.clone();
        opts_b.binding_map.insert(
            naga::ResourceBinding {
                group: 0,
                binding: 0,
            },
            1,
        );

        let src_hash = [0x42u8; 16];
        let key_a = compute_glsl_key(
            "drv-a",
            &src_hash,
            naga::ShaderStage::Fragment,
            "fs_main",
            &opts_a,
            false,
            true,
        );
        let key_b = compute_glsl_key(
            "drv-a",
            &src_hash,
            naga::ShaderStage::Fragment,
            "fs_main",
            &opts_b,
            false,
            true,
        );
        let key_vs = compute_glsl_key(
            "drv-a",
            &src_hash,
            naga::ShaderStage::Vertex,
            "fs_main",
            &opts_a,
            false,
            true,
        );
        assert_ne!(key_a, key_b);
        assert_ne!(key_a, key_vs);
        assert!(cache.load_glsl(&key_a).is_none());

        let stage = CachedGlslStage {
            glsl: "#version 300 es\nprecision highp float;\nlayout(location = 0) out vec4 o_col;\nvoid main() { o_col = vec4(1.0); }\n".into(),
            meta: super::super::PretranslatedGlslMeta {
                glsl_version: 300,
                writer_flags: opts_a.writer_flags.bits(),
                needs_binding_remap: true,
                clip_distance_count: 0,
                name_bindings: vec![
                    ("u_block".into(), super::super::BindingRegister::UniformBuffers, 0),
                    ("u_tex".into(), super::super::BindingRegister::Textures, 1),
                ],
                sampler_pairs: vec![(1, 0)],
                varyings: vec![(0, "o_col".into())],
            },
        };
        cache.store_glsl(key_a, stage.clone());
        cache.flush();
        let loaded = cache
            .load_glsl(&key_a)
            .expect("cached GLSL stage must load");
        assert_eq!(loaded, stage);

        // Corrupt payload is rejected and removed.
        let path = cache.glsl_entry_path(&key_a);
        let mut raw = fs::read(&path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xAA;
        fs::write(&path, &raw).unwrap();
        assert!(cache.load_glsl(&key_a).is_none());
        assert!(
            !path.exists(),
            "corrupt .ugsl file should be deleted on load"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_pretranslated_glsl_header_roundtrip_and_rejects_malformed() {
        let raw = "// __UNBOUND_GLES_PRETRANSLATED_V1__:300;3;1;2;0:0:u_cb,2:1:u_tex;1:0;0:v_pos,1:v_uv\n#version 300 es\nvoid main() {}\n";
        let (glsl, meta) =
            super::super::parse_pretranslated_glsl(raw).expect("valid header must parse");
        assert!(glsl.starts_with("#version 300 es\n"));
        assert_eq!(meta.glsl_version, 300);
        assert_eq!(meta.writer_flags, 3);
        assert!(meta.needs_binding_remap);
        assert_eq!(meta.clip_distance_count, 2);
        assert_eq!(
            meta.name_bindings,
            vec![
                (
                    "u_cb".into(),
                    super::super::BindingRegister::UniformBuffers,
                    0
                ),
                ("u_tex".into(), super::super::BindingRegister::Textures, 1),
            ]
        );
        assert_eq!(meta.sampler_pairs, vec![(1, 0)]);
        assert_eq!(meta.varyings, vec![(0, "v_pos".into()), (1, "v_uv".into())]);

        assert!(
            super::super::parse_pretranslated_glsl("#version 300 es\nvoid main() {}").is_none()
        );
        assert!(super::super::parse_pretranslated_glsl(
            "// __UNBOUND_GLES_PRETRANSLATED_V1__:300;3;9;0;;;\n#version 300 es\n"
        )
        .is_none());
        assert!(super::super::parse_pretranslated_glsl(
            "// __UNBOUND_GLES_PRETRANSLATED_V1__:300;3;1;0;9:0:bad;;\n#version 300 es\n"
        )
        .is_none());
    }
}
