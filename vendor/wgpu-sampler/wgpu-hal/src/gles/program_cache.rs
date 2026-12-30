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
const HEADER_LEN: usize = 40;
/// Maximum total cache size retained on disk before oldest entries are evicted.
const MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;
/// Target size after pruning so eviction does not thrash on every write.
const PRUNE_TARGET_BYTES: u64 = 48 * 1024 * 1024;
/// Sanity cap on any single driver program binary.
const MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;
/// Maximum pending background write requests kept in RAM.
const MAX_PENDING_WRITES: usize = 64;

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

    fn write_entry(&mut self, key: &[u8; 16], binary: &glow::ProgramBinary) {
        if binary.buffer.is_empty() || binary.buffer.len() > MAX_ENTRY_BYTES {
            return;
        }
        if fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let encoded = encode_entry(key, binary.format, &binary.buffer);
        let dst = self.entry_path(key);
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self.dir.join(format!(
            "{}.tmp.{}.{seq}",
            key_to_hex(key),
            std::process::id()
        ));
        let write_ok = fs::File::create(&tmp)
            .and_then(|mut f| f.write_all(&encoded))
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

    fn prune_oldest(&mut self) {
        let Ok(read_dir) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut entries: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
        let mut total = 0u64;
        let now = SystemTime::now();
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("ugpb") {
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
        if path.extension().and_then(|e| e.to_str()) != Some("ugpb") {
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
}
