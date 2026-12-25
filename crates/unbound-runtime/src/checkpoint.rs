//! Compact binary storage, compression, and typed metadata layer for Semantic PlayMode
//! Checkpoints (`SIM02-PLAYMODE-CHECKPOINTS`).
//!
//! Container format (`UBCP` v1, little-endian, zero JSON):
//! - Fixed 72-byte header with raw/compressed sizes, Tier 1/Tier 2/tables/globals byte breakdowns,
//!   frame count, simulation time, object/component counts, codec ID, and BLAKE3 integrity tag.
//! - Binary metadata block (checkpoint ID, optional label, capture timings, and optional typed
//!   frame-indexed `input_log`).
//! - Compressed `UBCK` v1 payload (`deflate` via `flate2`/`zlib-rs`, `lz4` via `lz4_flex`, or raw).

use anyhow::{Context, Result, bail};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub const UBCP_MAGIC: &[u8; 4] = b"UBCP";
pub const UBCP_VERSION: u16 = 1;
pub const UBCP_HEADER_SIZE: usize = 72;

pub const UBCK_MAGIC: u32 = 0x4B43_4255; // "UBCK"
pub const UBCR_MAGIC: u32 = 0x5243_4255; // "UBCR"

pub const CHECKPOINT_FLAG_INCLUDE_STATICS: u32 = 1 << 0;
pub const CHECKPOINT_FLAG_INCLUDE_SCRIPTABLE_OBJECTS: u32 = 1 << 1;
pub const CHECKPOINT_DEFAULT_FLAGS: u32 =
    CHECKPOINT_FLAG_INCLUDE_STATICS | CHECKPOINT_FLAG_INCLUDE_SCRIPTABLE_OBJECTS;

/// Compression codec for the `UBCP` checkpoint payload.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum CheckpointCompression {
    None = 0,
    Lz4 = 1,
    #[default]
    Deflate = 2,
}

impl CheckpointCompression {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "none" | "raw" => Ok(Self::None),
            "lz4" => Ok(Self::Lz4),
            "deflate" | "zlib" => Ok(Self::Deflate),
            other => bail!(
                "invalid checkpoint compression '{other}': expected 'deflate', 'lz4', or 'none'"
            ),
        }
    }

    pub fn from_u8(v: u8) -> Result<Self> {
        match v {
            0 => Ok(Self::None),
            1 => Ok(Self::Lz4),
            2 => Ok(Self::Deflate),
            other => bail!("unsupported UBCP compression codec {other}"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Lz4 => "lz4",
            Self::Deflate => "deflate",
        }
    }
}

/// Frame-indexed input event for deterministic Fast-Sim (`SIM01-NO-RENDER`) checkpoint replay.
#[derive(Clone, Debug, PartialEq)]
pub struct InputLogEvent {
    /// Relative frame offset from the restored checkpoint (`0` = first stepped frame).
    pub frame_offset: u32,
    pub kind: InputEventKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputEventKind {
    KeyDown {
        key: String,
    },
    KeyUp {
        key: String,
    },
    KeyPress {
        key: String,
        hold_frames: u32,
    },
    MouseMove {
        x: f32,
        y: f32,
    },
    MouseButton {
        button: u8,
        down: bool,
    },
    MouseClick {
        button: u8,
        x: f32,
        y: f32,
        hold_frames: u32,
    },
    MouseScroll {
        dx: f32,
        dy: f32,
    },
    Text {
        text: String,
    },
}

/// Fixed-layout C ABI metrics struct matching `EditorGuiNativeBridge.NativeCheckpointCaptureMetrics`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NativeCheckpointCaptureMetrics {
    pub raw_bytes: u32,
    pub tables_bytes: u32,
    pub globals_bytes: u32,
    pub tier1_bytes: u32,
    pub tier2_bytes: u32,
    pub frame_count: i32,
    pub sim_time: f64,
    pub scene_count: u32,
    pub game_object_count: u32,
    pub component_count: u32,
    pub tier2_behaviour_count: u32,
    pub tier2_field_count: u32,
    pub tier2_static_field_count: u32,
    pub tier2_scriptable_object_count: u32,
    pub skipped_field_count: u32,
    pub warning_count: u32,
    pub _pad0: u32,
    pub capture_ms: f64,
    pub tier1_capture_ms: f64,
    pub tier2_capture_ms: f64,
}

const _: () = assert!(std::mem::size_of::<NativeCheckpointCaptureMetrics>() == 96);
const _: () = assert!(std::mem::size_of::<NativeCheckpointRestoreHeader>() == 88);

/// Fixed-layout C ABI restore header matching `EditorGuiNativeBridge.NativeCheckpointRestoreHeader`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NativeCheckpointRestoreHeader {
    pub restored_objects: u32,
    pub recreated_objects: u32,
    pub destroyed_objects: u32,
    pub tier1_components_restored: u32,
    pub tier2_behaviours_restored: u32,
    pub tier2_fields_restored: u32,
    pub tier2_static_fields_restored: u32,
    pub tier2_scriptable_objects_restored: u32,
    pub skipped_fields_total: u32,
    pub warning_count: u32,
    pub restored_frame_count: i32,
    pub _pad0: i32,
    pub restored_sim_time: f64,
    pub deserialize_ms: f64,
    pub tier1_restore_ms: f64,
    pub tier2_restore_ms: f64,
    pub total_managed_restore_ms: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedFieldGroup {
    pub reason: String,
    pub type_name: String,
    pub sample_field: String,
    pub count: u32,
}

/// Structured RestoreFidelityReport returned from `checkpoint(action="restore")` / `replay`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RestoreFidelityReport {
    pub restored_objects: u32,
    pub recreated_objects: u32,
    pub destroyed_objects: u32,
    pub tier1_components_restored: u32,
    pub tier2_behaviours_restored: u32,
    pub tier2_fields_restored: u32,
    pub tier2_static_fields_restored: u32,
    pub tier2_scriptable_objects_restored: u32,
    pub skipped_fields_total: u32,
    pub restored_frame_count: i32,
    pub restored_sim_time: f64,
    pub decompress_ms: f64,
    pub deserialize_ms: f64,
    pub tier1_restore_ms: f64,
    pub tier2_restore_ms: f64,
    pub total_managed_restore_ms: f64,
    pub total_restore_ms: f64,
    pub first_resumed_frame_ms: Option<f64>,
    pub skipped_fields: Vec<SkippedFieldGroup>,
    pub warnings: Vec<String>,
}

/// Complete typed metadata + size/timing summary for a stored checkpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckpointSummary {
    pub id: String,
    pub name: String,
    pub path: Option<PathBuf>,
    pub created_unix_ms: u64,
    pub codec: CheckpointCompression,
    pub flags: u32,
    pub frame_count: i32,
    pub sim_time: f64,
    pub scene_count: u32,
    pub game_object_count: u32,
    pub component_count: u32,
    pub raw_bytes: u32,
    pub compressed_bytes: u32,
    pub container_bytes: u32,
    pub tables_bytes: u32,
    pub globals_bytes: u32,
    pub tier1_bytes: u32,
    pub tier2_bytes: u32,
    pub checksum: u32,
    pub tier2_behaviour_count: u32,
    pub tier2_field_count: u32,
    pub tier2_static_field_count: u32,
    pub tier2_scriptable_object_count: u32,
    pub skipped_field_count: u32,
    pub warning_count: u32,
    pub capture_ms: f64,
    pub tier1_capture_ms: f64,
    pub tier2_capture_ms: f64,
    pub compress_ms: f64,
    pub input_log: Vec<InputLogEvent>,
}

/// Decodes a binary `UBCR` fidelity report buffer emitted by `RestorePlayModeCheckpoint`.
pub fn decode_ubcr_report(
    header: NativeCheckpointRestoreHeader,
    bytes: &[u8],
    decompress_ms: f64,
    total_restore_ms: f64,
) -> Result<RestoreFidelityReport> {
    let mut r = SliceReader::new(bytes);
    let magic = r.read_u32()?;
    if magic != UBCR_MAGIC {
        bail!("invalid UBCR report magic 0x{magic:08X}");
    }
    let version = r.read_u16()?;
    if version != 1 {
        bail!("unsupported UBCR report version {version}");
    }
    let group_count = r.read_u16()? as usize;
    let mut skipped_fields = Vec::with_capacity(group_count);
    for _ in 0..group_count {
        let count = r.read_u32()?;
        let reason = r.read_var_str()?;
        let type_name = r.read_var_str()?;
        let sample_field = r.read_var_str()?;
        skipped_fields.push(SkippedFieldGroup {
            reason,
            type_name,
            sample_field,
            count,
        });
    }
    let warn_count = r.read_u16()? as usize;
    let mut warnings = Vec::with_capacity(warn_count);
    for _ in 0..warn_count {
        warnings.push(r.read_var_str()?);
    }

    Ok(RestoreFidelityReport {
        restored_objects: header.restored_objects,
        recreated_objects: header.recreated_objects,
        destroyed_objects: header.destroyed_objects,
        tier1_components_restored: header.tier1_components_restored,
        tier2_behaviours_restored: header.tier2_behaviours_restored,
        tier2_fields_restored: header.tier2_fields_restored,
        tier2_static_fields_restored: header.tier2_static_fields_restored,
        tier2_scriptable_objects_restored: header.tier2_scriptable_objects_restored,
        skipped_fields_total: header.skipped_fields_total,
        restored_frame_count: header.restored_frame_count,
        restored_sim_time: header.restored_sim_time,
        decompress_ms,
        deserialize_ms: header.deserialize_ms,
        tier1_restore_ms: header.tier1_restore_ms,
        tier2_restore_ms: header.tier2_restore_ms,
        total_managed_restore_ms: header.total_managed_restore_ms,
        total_restore_ms,
        first_resumed_frame_ms: None,
        skipped_fields,
        warnings,
    })
}

fn blake3_u32(bytes: &[u8]) -> u32 {
    let hash = blake3::hash(bytes);
    let b = hash.as_bytes();
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

pub fn compress_payload(raw: &[u8], codec: CheckpointCompression) -> Result<(Vec<u8>, f64)> {
    let start = Instant::now();
    let out = match codec {
        CheckpointCompression::None => raw.to_vec(),
        CheckpointCompression::Lz4 => lz4_flex::compress_prepend_size(raw),
        CheckpointCompression::Deflate => {
            // Fast level 1 deflate via zlib-rs gives ~4-7x compression with sub-millisecond decode.
            let mut enc =
                DeflateEncoder::new(Vec::with_capacity(raw.len() / 3), Compression::fast());
            enc.write_all(raw)?;
            enc.finish()?
        }
    };
    Ok((out, start.elapsed().as_secs_f64() * 1000.0))
}

/// Maximum raw (uncompressed) `UBCK` payload allowed when decompressing a `UBCP` container (512 MiB).
pub const MAX_UBCK_RAW_BYTES: usize = 512 * 1024 * 1024;
const MAX_UBCP_META_BYTES: usize = 16 * 1024 * 1024;

pub fn validate_checkpoint_id(raw: &str) -> Result<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("checkpoint 'id' cannot be empty");
    }
    if trimmed.len() > 128 {
        bail!("checkpoint 'id' exceeds 128 characters");
    }
    if trimmed.starts_with('.') || trimmed.contains("..") {
        bail!("checkpoint 'id' cannot start with '.' or contain '..'");
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
    {
        bail!("checkpoint 'id' may only contain ASCII letters, digits, '-', '_', and '.'");
    }
    Ok(trimmed)
}

pub fn decompress_payload(
    compressed: &[u8],
    codec: CheckpointCompression,
    expected_raw_len: usize,
) -> Result<(Vec<u8>, f64)> {
    if expected_raw_len > MAX_UBCK_RAW_BYTES {
        bail!(
            "checkpoint raw size {expected_raw_len} exceeds maximum allowed {MAX_UBCK_RAW_BYTES} bytes"
        );
    }
    let start = Instant::now();
    let out = match codec {
        CheckpointCompression::None => {
            if compressed.len() != expected_raw_len {
                bail!(
                    "uncompressed checkpoint size mismatch: header={expected_raw_len}, payload={}",
                    compressed.len()
                );
            }
            compressed.to_vec()
        }
        CheckpointCompression::Lz4 => {
            if compressed.len() < 4 {
                bail!("truncated LZ4 checkpoint payload (missing 4-byte size prefix)");
            }
            let prepended_len =
                u32::from_le_bytes([compressed[0], compressed[1], compressed[2], compressed[3]])
                    as usize;
            if prepended_len != expected_raw_len {
                bail!(
                    "LZ4 checkpoint size mismatch: header={expected_raw_len}, lz4_prefix={prepended_len}"
                );
            }
            lz4_flex::decompress(&compressed[4..], expected_raw_len)
                .map_err(|e| anyhow::anyhow!("LZ4 checkpoint decompression failed: {e}"))?
        }
        CheckpointCompression::Deflate => {
            let cap = expected_raw_len.min(compressed.len().saturating_mul(8).max(4096));
            let mut dec = DeflateDecoder::new(compressed).take(expected_raw_len as u64 + 1);
            let mut buf = Vec::with_capacity(cap);
            dec.read_to_end(&mut buf)?;
            if buf.len() > expected_raw_len {
                bail!(
                    "Deflate checkpoint decompressed beyond expected raw size ({expected_raw_len} bytes)"
                );
            }
            buf
        }
    };
    Ok((out, start.elapsed().as_secs_f64() * 1000.0))
}

fn encode_meta_block(summary: &CheckpointSummary) -> Vec<u8> {
    let mut w = Vec::with_capacity(256);
    write_var_str(&mut w, &summary.id);
    write_var_str(&mut w, &summary.name);
    w.extend_from_slice(&summary.tier2_behaviour_count.to_le_bytes());
    w.extend_from_slice(&summary.tier2_field_count.to_le_bytes());
    w.extend_from_slice(&summary.tier2_static_field_count.to_le_bytes());
    w.extend_from_slice(&summary.tier2_scriptable_object_count.to_le_bytes());
    w.extend_from_slice(&summary.skipped_field_count.to_le_bytes());
    w.extend_from_slice(&summary.warning_count.to_le_bytes());
    w.extend_from_slice(&summary.capture_ms.to_le_bytes());
    w.extend_from_slice(&summary.tier1_capture_ms.to_le_bytes());
    w.extend_from_slice(&summary.tier2_capture_ms.to_le_bytes());
    w.extend_from_slice(&summary.compress_ms.to_le_bytes());

    write_var_u32(&mut w, summary.input_log.len() as u32);
    for ev in &summary.input_log {
        write_var_u32(&mut w, ev.frame_offset);
        match &ev.kind {
            InputEventKind::KeyDown { key } => {
                w.push(1);
                write_var_str(&mut w, key);
            }
            InputEventKind::KeyUp { key } => {
                w.push(2);
                write_var_str(&mut w, key);
            }
            InputEventKind::KeyPress { key, hold_frames } => {
                w.push(3);
                write_var_str(&mut w, key);
                write_var_u32(&mut w, *hold_frames);
            }
            InputEventKind::MouseMove { x, y } => {
                w.push(4);
                w.extend_from_slice(&x.to_le_bytes());
                w.extend_from_slice(&y.to_le_bytes());
            }
            InputEventKind::MouseButton { button, down } => {
                w.push(5);
                w.push(*button);
                w.push(u8::from(*down));
            }
            InputEventKind::MouseClick {
                button,
                x,
                y,
                hold_frames,
            } => {
                w.push(6);
                w.push(*button);
                w.extend_from_slice(&x.to_le_bytes());
                w.extend_from_slice(&y.to_le_bytes());
                write_var_u32(&mut w, *hold_frames);
            }
            InputEventKind::MouseScroll { dx, dy } => {
                w.push(7);
                w.extend_from_slice(&dx.to_le_bytes());
                w.extend_from_slice(&dy.to_le_bytes());
            }
            InputEventKind::Text { text } => {
                w.push(8);
                write_var_str(&mut w, text);
            }
        }
    }
    w
}

fn decode_meta_block(bytes: &[u8]) -> Result<MetaFields> {
    let mut r = SliceReader::new(bytes);
    let id = r.read_var_str()?;
    let name = r.read_var_str()?;
    let tier2_behaviour_count = r.read_u32()?;
    let tier2_field_count = r.read_u32()?;
    let tier2_static_field_count = r.read_u32()?;
    let tier2_scriptable_object_count = r.read_u32()?;
    let skipped_field_count = r.read_u32()?;
    let warning_count = r.read_u32()?;
    let capture_ms = r.read_f64()?;
    let tier1_capture_ms = r.read_f64()?;
    let tier2_capture_ms = r.read_f64()?;
    let compress_ms = r.read_f64()?;

    let event_count = r.read_var_u32()? as usize;
    let remaining = bytes.len().saturating_sub(r.pos);
    if event_count > remaining {
        bail!(
            "corrupted checkpoint metadata: input event count {event_count} exceeds remaining {remaining} bytes"
        );
    }
    let mut input_log = Vec::with_capacity(event_count.min(4096));
    for _ in 0..event_count {
        let frame_offset = r.read_var_u32()?;
        let kind_tag = r.read_u8()?;
        let kind = match kind_tag {
            1 => InputEventKind::KeyDown {
                key: r.read_var_str()?,
            },
            2 => InputEventKind::KeyUp {
                key: r.read_var_str()?,
            },
            3 => InputEventKind::KeyPress {
                key: r.read_var_str()?,
                hold_frames: r.read_var_u32()?,
            },
            4 => InputEventKind::MouseMove {
                x: r.read_f32()?,
                y: r.read_f32()?,
            },
            5 => InputEventKind::MouseButton {
                button: r.read_u8()?,
                down: r.read_u8()? != 0,
            },
            6 => InputEventKind::MouseClick {
                button: r.read_u8()?,
                x: r.read_f32()?,
                y: r.read_f32()?,
                hold_frames: r.read_var_u32()?,
            },
            7 => InputEventKind::MouseScroll {
                dx: r.read_f32()?,
                dy: r.read_f32()?,
            },
            8 => InputEventKind::Text {
                text: r.read_var_str()?,
            },
            other => bail!("unknown input_log event tag {other}"),
        };
        input_log.push(InputLogEvent { frame_offset, kind });
    }
    Ok(MetaFields {
        id,
        name,
        tier2_behaviour_count,
        tier2_field_count,
        tier2_static_field_count,
        tier2_scriptable_object_count,
        skipped_field_count,
        warning_count,
        capture_ms,
        tier1_capture_ms,
        tier2_capture_ms,
        compress_ms,
        input_log,
    })
}

struct MetaFields {
    id: String,
    name: String,
    tier2_behaviour_count: u32,
    tier2_field_count: u32,
    tier2_static_field_count: u32,
    tier2_scriptable_object_count: u32,
    skipped_field_count: u32,
    warning_count: u32,
    capture_ms: f64,
    tier1_capture_ms: f64,
    tier2_capture_ms: f64,
    compress_ms: f64,
    input_log: Vec<InputLogEvent>,
}

/// Encodes a `UBCP` v1 container from raw `UBCK` bytes and capture metrics.
pub fn encode_ubcp(
    id: String,
    name: String,
    raw_ubck: &[u8],
    metrics: NativeCheckpointCaptureMetrics,
    flags: u32,
    codec: CheckpointCompression,
    input_log: Vec<InputLogEvent>,
) -> Result<(Vec<u8>, CheckpointSummary)> {
    let checksum = blake3_u32(raw_ubck);
    let (compressed, compress_ms) = compress_payload(raw_ubck, codec)?;
    let created_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let mut summary = CheckpointSummary {
        id,
        name,
        path: None,
        created_unix_ms,
        codec,
        flags,
        frame_count: metrics.frame_count,
        sim_time: metrics.sim_time,
        scene_count: metrics.scene_count,
        game_object_count: metrics.game_object_count,
        component_count: metrics.component_count,
        raw_bytes: raw_ubck.len() as u32,
        compressed_bytes: compressed.len() as u32,
        container_bytes: 0,
        tables_bytes: metrics.tables_bytes,
        globals_bytes: metrics.globals_bytes,
        tier1_bytes: metrics.tier1_bytes,
        tier2_bytes: metrics.tier2_bytes,
        checksum,
        tier2_behaviour_count: metrics.tier2_behaviour_count,
        tier2_field_count: metrics.tier2_field_count,
        tier2_static_field_count: metrics.tier2_static_field_count,
        tier2_scriptable_object_count: metrics.tier2_scriptable_object_count,
        skipped_field_count: metrics.skipped_field_count,
        warning_count: metrics.warning_count,
        capture_ms: metrics.capture_ms,
        tier1_capture_ms: metrics.tier1_capture_ms,
        tier2_capture_ms: metrics.tier2_capture_ms,
        compress_ms,
        input_log,
    };

    let meta = encode_meta_block(&summary);
    let total_len = UBCP_HEADER_SIZE + meta.len() + compressed.len();
    summary.container_bytes = total_len as u32;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(UBCP_MAGIC);
    out.extend_from_slice(&UBCP_VERSION.to_le_bytes());
    out.push(codec as u8);
    out.push((flags & 0xFF) as u8);
    out.extend_from_slice(&created_unix_ms.to_le_bytes());
    out.extend_from_slice(&metrics.frame_count.to_le_bytes());
    out.extend_from_slice(&metrics.sim_time.to_le_bytes());
    out.extend_from_slice(&metrics.scene_count.to_le_bytes());
    out.extend_from_slice(&metrics.game_object_count.to_le_bytes());
    out.extend_from_slice(&metrics.component_count.to_le_bytes());
    out.extend_from_slice(&summary.raw_bytes.to_le_bytes());
    out.extend_from_slice(&summary.compressed_bytes.to_le_bytes());
    out.extend_from_slice(&summary.tables_bytes.to_le_bytes());
    out.extend_from_slice(&summary.globals_bytes.to_le_bytes());
    out.extend_from_slice(&summary.tier1_bytes.to_le_bytes());
    out.extend_from_slice(&summary.tier2_bytes.to_le_bytes());
    out.extend_from_slice(&checksum.to_le_bytes());
    out.extend_from_slice(&(meta.len() as u32).to_le_bytes());
    debug_assert_eq!(out.len(), UBCP_HEADER_SIZE);
    out.extend_from_slice(&meta);
    out.extend_from_slice(&compressed);

    Ok((out, summary))
}

/// Parses `UBCP` v1 header + metadata without decompressing the payload (fast `list`/`inspect`).
pub fn inspect_ubcp(bytes: &[u8], path: Option<PathBuf>) -> Result<(CheckpointSummary, usize)> {
    inspect_ubcp_with_total_len(bytes, bytes.len(), path)
}

fn inspect_ubcp_with_total_len(
    header_and_meta: &[u8],
    total_container_bytes: usize,
    path: Option<PathBuf>,
) -> Result<(CheckpointSummary, usize)> {
    if header_and_meta.len() < UBCP_HEADER_SIZE {
        bail!(
            "checkpoint buffer too short ({} bytes < {UBCP_HEADER_SIZE})",
            header_and_meta.len()
        );
    }
    if &header_and_meta[0..4] != UBCP_MAGIC {
        bail!("invalid checkpoint container magic; expected UBCP");
    }
    let mut r = SliceReader::new(&header_and_meta[4..UBCP_HEADER_SIZE]);
    let version = r.read_u16()?;
    if version != UBCP_VERSION {
        bail!("unsupported UBCP container version {version}");
    }
    let codec = CheckpointCompression::from_u8(r.read_u8()?)?;
    let flags = u32::from(r.read_u8()?);
    let created_unix_ms = r.read_u64()?;
    let frame_count = r.read_i32()?;
    let sim_time = r.read_f64()?;
    let scene_count = r.read_u32()?;
    let game_object_count = r.read_u32()?;
    let component_count = r.read_u32()?;
    let raw_bytes = r.read_u32()?;
    let compressed_bytes = r.read_u32()?;
    let tables_bytes = r.read_u32()?;
    let globals_bytes = r.read_u32()?;
    let tier1_bytes = r.read_u32()?;
    let tier2_bytes = r.read_u32()?;
    let checksum = r.read_u32()?;
    let meta_len = r.read_u32()? as usize;
    if meta_len > MAX_UBCP_META_BYTES {
        bail!("checkpoint metadata length {meta_len} exceeds limit {MAX_UBCP_META_BYTES}");
    }

    let payload_offset = UBCP_HEADER_SIZE
        .checked_add(meta_len)
        .ok_or_else(|| anyhow::anyhow!("metadata length overflow"))?;
    if payload_offset > header_and_meta.len() {
        bail!(
            "truncated UBCP metadata: expected {payload_offset} bytes, got {}",
            header_and_meta.len()
        );
    }
    let payload_end = payload_offset
        .checked_add(compressed_bytes as usize)
        .ok_or_else(|| anyhow::anyhow!("payload length overflow"))?;
    if payload_end > total_container_bytes {
        bail!(
            "truncated UBCP container: expected {payload_end} bytes, got {total_container_bytes}"
        );
    }

    let meta = decode_meta_block(&header_and_meta[UBCP_HEADER_SIZE..payload_offset])?;
    let summary = CheckpointSummary {
        id: meta.id,
        name: meta.name,
        path,
        created_unix_ms,
        codec,
        flags,
        frame_count,
        sim_time,
        scene_count,
        game_object_count,
        component_count,
        raw_bytes,
        compressed_bytes,
        container_bytes: total_container_bytes as u32,
        tables_bytes,
        globals_bytes,
        tier1_bytes,
        tier2_bytes,
        checksum,
        tier2_behaviour_count: meta.tier2_behaviour_count,
        tier2_field_count: meta.tier2_field_count,
        tier2_static_field_count: meta.tier2_static_field_count,
        tier2_scriptable_object_count: meta.tier2_scriptable_object_count,
        skipped_field_count: meta.skipped_field_count,
        warning_count: meta.warning_count,
        capture_ms: meta.capture_ms,
        tier1_capture_ms: meta.tier1_capture_ms,
        tier2_capture_ms: meta.tier2_capture_ms,
        compress_ms: meta.compress_ms,
        input_log: meta.input_log,
    };
    Ok((summary, payload_offset))
}

fn inspect_ubcp_file(path: &Path) -> Result<CheckpointSummary> {
    let mut file =
        fs::File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let total_len = file.metadata()?.len() as usize;
    if total_len < UBCP_HEADER_SIZE {
        bail!("checkpoint file too short ({total_len} bytes < {UBCP_HEADER_SIZE})");
    }
    let mut hdr = [0u8; UBCP_HEADER_SIZE];
    file.read_exact(&mut hdr)?;
    let meta_len = u32::from_le_bytes(
        hdr[UBCP_HEADER_SIZE - 4..UBCP_HEADER_SIZE]
            .try_into()
            .unwrap(),
    ) as usize;
    if meta_len > MAX_UBCP_META_BYTES {
        bail!("checkpoint metadata length {meta_len} exceeds limit {MAX_UBCP_META_BYTES}");
    }
    let prefix_len = UBCP_HEADER_SIZE
        .checked_add(meta_len)
        .ok_or_else(|| anyhow::anyhow!("metadata length overflow"))?;
    if prefix_len > total_len {
        bail!("truncated UBCP metadata in {}", path.display());
    }
    let mut prefix = Vec::with_capacity(prefix_len);
    prefix.extend_from_slice(&hdr);
    prefix.resize(prefix_len, 0);
    file.read_exact(&mut prefix[UBCP_HEADER_SIZE..])?;
    Ok(inspect_ubcp_with_total_len(&prefix, total_len, Some(path.to_path_buf()))?.0)
}

/// Decodes, decompresses, and integrity-verifies a `UBCP` container into raw `UBCK` bytes.
pub fn decode_ubcp(
    bytes: &[u8],
    path: Option<PathBuf>,
) -> Result<(CheckpointSummary, Vec<u8>, f64)> {
    let (summary, payload_offset) = inspect_ubcp(bytes, path)?;
    let compressed = &bytes[payload_offset..payload_offset + summary.compressed_bytes as usize];
    let (raw, decompress_ms) =
        decompress_payload(compressed, summary.codec, summary.raw_bytes as usize)?;
    if raw.len() != summary.raw_bytes as usize {
        bail!(
            "checkpoint raw size mismatch: header={}, decompressed={}",
            summary.raw_bytes,
            raw.len()
        );
    }
    let actual_checksum = blake3_u32(&raw);
    if actual_checksum != summary.checksum {
        bail!(
            "checkpoint integrity check failed: expected 0x{:08X}, got 0x{:08X}",
            summary.checksum,
            actual_checksum
        );
    }
    Ok((summary, raw, decompress_ms))
}

struct StoredCheckpoint {
    summary: CheckpointSummary,
    container_bytes: Vec<u8>,
}

/// Session-scoped checkpoint store backed by in-memory cache + `<unbound_dir>/checkpoints/*.ubcp`.
pub struct CheckpointStore {
    dir: PathBuf,
    entries: BTreeMap<String, StoredCheckpoint>,
    next_seq: u64,
}

impl CheckpointStore {
    pub fn new(unbound_dir: &Path) -> Self {
        Self {
            dir: unbound_dir.join("checkpoints"),
            entries: BTreeMap::new(),
            next_seq: 1,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn allocate_id(&mut self, requested: Option<&str>) -> Result<String> {
        if let Some(raw) = requested {
            return Ok(validate_checkpoint_id(raw)?.to_string());
        }
        loop {
            let candidate = format!("cp-{:04}", self.next_seq);
            self.next_seq += 1;
            if !self.entries.contains_key(&candidate)
                && !self.dir.join(format!("{candidate}.ubcp")).exists()
            {
                return Ok(candidate);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save(
        &mut self,
        id: Option<&str>,
        name: Option<&str>,
        raw_ubck: &[u8],
        metrics: NativeCheckpointCaptureMetrics,
        flags: u32,
        codec: CheckpointCompression,
        input_log: Vec<InputLogEvent>,
        persist_to_disk: bool,
        custom_path: Option<&Path>,
    ) -> Result<CheckpointSummary> {
        let resolved_id = self.allocate_id(id)?;
        let resolved_name = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&resolved_id)
            .to_string();

        let (container, mut summary) = encode_ubcp(
            resolved_id.clone(),
            resolved_name,
            raw_ubck,
            metrics,
            flags,
            codec,
            input_log,
        )?;

        if persist_to_disk || custom_path.is_some() {
            let out_path = if let Some(p) = custom_path {
                p.to_path_buf()
            } else {
                self.dir.join(format!("{resolved_id}.ubcp"))
            };
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create checkpoint directory {}", parent.display())
                })?;
            }
            fs::write(&out_path, &container).with_context(|| {
                format!("failed to write checkpoint file {}", out_path.display())
            })?;
            summary.path = Some(out_path);
        }

        self.entries.insert(
            resolved_id,
            StoredCheckpoint {
                summary: summary.clone(),
                container_bytes: container,
            },
        );
        Ok(summary)
    }

    pub fn load_for_restore(
        &self,
        id: Option<&str>,
        path: Option<&Path>,
    ) -> Result<(CheckpointSummary, Vec<u8>, f64)> {
        if let Some(p) = path {
            let bytes = fs::read(p)
                .with_context(|| format!("failed to read checkpoint file {}", p.display()))?;
            return decode_ubcp(&bytes, Some(p.to_path_buf()));
        }
        let Some(raw_key) = id else {
            bail!("checkpoint restore requires 'id' or 'path'");
        };
        let key = validate_checkpoint_id(raw_key)?;
        if let Some(stored) = self.entries.get(key) {
            return decode_ubcp(&stored.container_bytes, stored.summary.path.clone());
        }
        let disk_path = self.dir.join(format!("{key}.ubcp"));
        if disk_path.exists() {
            let bytes = fs::read(&disk_path)
                .with_context(|| format!("failed to read checkpoint {}", disk_path.display()))?;
            return decode_ubcp(&bytes, Some(disk_path));
        }
        bail!("checkpoint '{key}' not found");
    }

    pub fn inspect(&self, id: Option<&str>, path: Option<&Path>) -> Result<CheckpointSummary> {
        if let Some(p) = path {
            return inspect_ubcp_file(p);
        }
        let Some(raw_key) = id else {
            bail!("checkpoint inspect requires 'id' or 'path'");
        };
        let key = validate_checkpoint_id(raw_key)?;
        if let Some(stored) = self.entries.get(key) {
            return Ok(stored.summary.clone());
        }
        let disk_path = self.dir.join(format!("{key}.ubcp"));
        if disk_path.exists() {
            return inspect_ubcp_file(&disk_path);
        }
        bail!("checkpoint '{key}' not found");
    }

    pub fn list(&self) -> Vec<CheckpointSummary> {
        let mut by_id: BTreeMap<String, CheckpointSummary> = BTreeMap::new();
        for (id, stored) in &self.entries {
            by_id.insert(id.clone(), stored.summary.clone());
        }
        if let Ok(rd) = fs::read_dir(&self.dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("ubcp") {
                    continue;
                }
                if let Ok(summary) = inspect_ubcp_file(&p) {
                    by_id.entry(summary.id.clone()).or_insert(summary);
                }
            }
        }
        by_id.into_values().collect()
    }

    pub fn delete(&mut self, id: &str) -> Result<bool> {
        let key = validate_checkpoint_id(id)?;
        let mut removed = self.entries.remove(key).is_some();
        let disk_path = self.dir.join(format!("{key}.ubcp"));
        if disk_path.exists() {
            fs::remove_file(&disk_path)
                .with_context(|| format!("failed to delete {}", disk_path.display()))?;
            removed = true;
        }
        Ok(removed)
    }

    /// Evicts any cached in-memory entry whose persisted file matches `path`.
    pub fn evict_path(&mut self, path: &Path) -> bool {
        let canonical = fs::canonicalize(path).ok();
        let before = self.entries.len();
        self.entries.retain(|_, stored| {
            let Some(stored_path) = stored.summary.path.as_deref() else {
                return true;
            };
            if stored_path == path {
                return false;
            }
            if let (Some(c_target), Ok(c_stored)) = (&canonical, fs::canonicalize(stored_path)) {
                return c_target != &c_stored;
            }
            true
        });
        self.entries.len() < before
    }
}

// ------------------------------------------------------------------ Binary Helpers

fn write_var_u32(out: &mut Vec<u8>, mut v: u32) {
    while v >= 0x80 {
        out.push(((v & 0x7F) as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn write_var_str(out: &mut Vec<u8>, s: &str) {
    write_var_u32(out, s.len() as u32);
    out.extend_from_slice(s.as_bytes());
}

struct SliceReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> SliceReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| anyhow::anyhow!("reader offset overflow"))?;
        if end > self.bytes.len() {
            bail!(
                "unexpected EOF in checkpoint binary stream (need {n}, remaining {})",
                self.bytes.len().saturating_sub(self.pos)
            );
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn read_u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn read_i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn read_u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn read_f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn read_f64(&mut self) -> Result<f64> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn read_var_u32(&mut self) -> Result<u32> {
        let mut res = 0u32;
        let mut shift = 0u32;
        loop {
            let b = self.read_u8()?;
            res |= u32::from(b & 0x7F) << shift;
            if (b & 0x80) == 0 {
                return Ok(res);
            }
            shift += 7;
            if shift >= 35 {
                bail!("malformed varint u32 in checkpoint metadata");
            }
        }
    }

    fn read_var_str(&mut self) -> Result<String> {
        let len = self.read_var_u32()? as usize;
        let slice = self.take(len)?;
        Ok(String::from_utf8(slice.to_vec())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ubcp_roundtrip_deflate_lz4_and_raw() {
        let raw: Vec<u8> = (0..16_384u32)
            .flat_map(|i| ((i % 97) as u8).to_le_bytes())
            .collect();
        let metrics = NativeCheckpointCaptureMetrics {
            raw_bytes: raw.len() as u32,
            tables_bytes: 1200,
            globals_bytes: 180,
            tier1_bytes: 7000,
            tier2_bytes: 7940,
            frame_count: 120,
            sim_time: 2.0,
            scene_count: 2,
            game_object_count: 42,
            component_count: 130,
            tier2_behaviour_count: 18,
            tier2_field_count: 95,
            tier2_static_field_count: 7,
            tier2_scriptable_object_count: 3,
            skipped_field_count: 2,
            warning_count: 1,
            _pad0: 0,
            capture_ms: 1.4,
            tier1_capture_ms: 0.6,
            tier2_capture_ms: 0.7,
        };
        let input_log = vec![
            InputLogEvent {
                frame_offset: 0,
                kind: InputEventKind::KeyPress {
                    key: "Space".into(),
                    hold_frames: 3,
                },
            },
            InputLogEvent {
                frame_offset: 10,
                kind: InputEventKind::MouseClick {
                    button: 0,
                    x: 320.0,
                    y: 240.0,
                    hold_frames: 1,
                },
            },
        ];

        for codec in [
            CheckpointCompression::None,
            CheckpointCompression::Lz4,
            CheckpointCompression::Deflate,
        ] {
            let (container, summary) = encode_ubcp(
                "cp-test".into(),
                "BossPhase2".into(),
                &raw,
                metrics,
                CHECKPOINT_DEFAULT_FLAGS,
                codec,
                input_log.clone(),
            )
            .unwrap();
            assert_eq!(summary.frame_count, 120);
            assert_eq!(summary.raw_bytes, raw.len() as u32);
            if codec != CheckpointCompression::None {
                assert!(summary.compressed_bytes < summary.raw_bytes / 4);
            }

            let (inspected, _) = inspect_ubcp(&container, None).unwrap();
            assert_eq!(inspected.id, "cp-test");
            assert_eq!(inspected.name, "BossPhase2");
            assert_eq!(inspected.input_log, input_log);
            assert_eq!(inspected.tier1_bytes, 7000);
            assert_eq!(inspected.tier2_bytes, 7940);

            let (decoded_summary, decoded_raw, decompress_ms) =
                decode_ubcp(&container, None).unwrap();
            assert_eq!(decoded_summary.checksum, summary.checksum);
            assert_eq!(decoded_raw, raw);
            assert!(decompress_ms >= 0.0);
        }
    }

    #[test]
    fn ubcp_rejects_corrupted_payload() {
        let raw = vec![42u8; 4096];
        let metrics = NativeCheckpointCaptureMetrics {
            raw_bytes: raw.len() as u32,
            ..Default::default()
        };
        let (mut container, _) = encode_ubcp(
            "corrupt".into(),
            "corrupt".into(),
            &raw,
            metrics,
            CHECKPOINT_DEFAULT_FLAGS,
            CheckpointCompression::None,
            Vec::new(),
        )
        .unwrap();
        let last = container.len() - 1;
        container[last] ^= 0xFF;
        let err = decode_ubcp(&container, None).unwrap_err();
        assert!(err.to_string().contains("integrity check failed"));
    }

    #[test]
    fn ubcr_report_decode_roundtrip() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&UBCR_MAGIC.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // 1 skipped group
        buf.extend_from_slice(&3u32.to_le_bytes());
        write_var_str(&mut buf, "delegate_or_event");
        write_var_str(&mut buf, "System.Action");
        write_var_str(&mut buf, "Player.OnDeath");
        buf.extend_from_slice(&1u16.to_le_bytes()); // 1 warning
        write_var_str(&mut buf, "Stopped 1 coroutine");

        let hdr = NativeCheckpointRestoreHeader {
            restored_objects: 10,
            recreated_objects: 2,
            destroyed_objects: 1,
            tier1_components_restored: 25,
            tier2_behaviours_restored: 4,
            tier2_fields_restored: 30,
            tier2_static_fields_restored: 5,
            tier2_scriptable_objects_restored: 1,
            skipped_fields_total: 3,
            warning_count: 1,
            restored_frame_count: 120,
            restored_sim_time: 2.0,
            ..Default::default()
        };
        let report = decode_ubcr_report(hdr, &buf, 0.25, 1.5).unwrap();
        assert_eq!(report.restored_objects, 10);
        assert_eq!(report.recreated_objects, 2);
        assert_eq!(report.destroyed_objects, 1);
        assert_eq!(report.skipped_fields.len(), 1);
        assert_eq!(report.skipped_fields[0].reason, "delegate_or_event");
        assert_eq!(report.skipped_fields[0].count, 3);
        assert_eq!(report.warnings, vec!["Stopped 1 coroutine"]);
    }

    #[test]
    fn checkpoint_store_rejects_path_traversal_and_evicts_deleted_path() {
        let tmp =
            std::env::temp_dir().join(format!("unbound-cp-store-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let mut store = CheckpointStore::new(&tmp);

        for bad in [
            "",
            ".",
            "..",
            "../escape",
            "a/b",
            "a\\b",
            ".hidden",
            "foo..bar",
        ] {
            assert!(
                store.allocate_id(Some(bad)).is_err(),
                "expected reject for {bad:?}"
            );
            assert!(store.load_for_restore(Some(bad), None).is_err());
            assert!(store.inspect(Some(bad), None).is_err());
            assert!(store.delete(bad).is_err());
        }

        let raw = vec![7u8; 256];
        let metrics = NativeCheckpointCaptureMetrics {
            raw_bytes: raw.len() as u32,
            ..Default::default()
        };
        let saved = store
            .save(
                Some("safe-id.v1"),
                Some("Safe"),
                &raw,
                metrics,
                CHECKPOINT_DEFAULT_FLAGS,
                CheckpointCompression::Lz4,
                Vec::new(),
                true,
                None,
            )
            .unwrap();
        let path = saved.path.clone().unwrap();
        assert!(path.exists());
        assert_eq!(store.list().len(), 1);

        // Deleting by path must remove both disk file and cached entry
        assert!(store.evict_path(&path));
        fs::remove_file(&path).unwrap();
        assert!(store.list().is_empty());
        assert!(store.load_for_restore(Some("safe-id.v1"), None).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn decompress_payload_rejects_oversized_and_mismatched_streams() {
        // Oversized header rejected immediately without allocation
        let err = decompress_payload(
            &[0u8; 16],
            CheckpointCompression::Deflate,
            MAX_UBCK_RAW_BYTES + 1,
        )
        .unwrap_err();
        assert!(err.to_string().contains("exceeds maximum"));

        // Deflate bomb exceeding declared expected_raw_len is stopped early
        let big = vec![0u8; 64 * 1024];
        let (compressed, _) = compress_payload(&big, CheckpointCompression::Deflate).unwrap();
        let err =
            decompress_payload(&compressed, CheckpointCompression::Deflate, 1024).unwrap_err();
        assert!(err.to_string().contains("beyond expected raw size"));

        // LZ4 forged prepended length mismatch rejected before allocation
        let (mut lz4_bytes, _) = compress_payload(&[1u8; 128], CheckpointCompression::Lz4).unwrap();
        lz4_bytes[0..4].copy_from_slice(&999_999u32.to_le_bytes());
        let err = decompress_payload(&lz4_bytes, CheckpointCompression::Lz4, 128).unwrap_err();
        assert!(err.to_string().contains("size mismatch"));
    }
}
