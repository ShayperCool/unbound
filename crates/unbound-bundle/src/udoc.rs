//! Compressed binary Unity document container (`.udoc`) for standalone mobile and desktop builds.
//!
//! Supports three wire representations transparently decoded by [`decode`] / [`decode_owned`] /
//! [`decode_cow`]:
//! - Raw `UYB2` passthrough (used for tiny payloads and for DEFLATE-compressed archives such as
//!   Android APKs via [`encode_for_zip_archive`] so ZIP DEFLATE compresses `UYB2` once without
//!   `DEFLATE(UDZ1 LZ4)` double-compression or an extra runtime LZ4 decode buffer).
//! - `UDZ1` LZ4 block envelope (fast decompression for unpacked/non-ZIP mobile & bundle storage).
//! - `UDZ2` Deflate envelope (compact storage for standalone desktop builds).
//!
//! Layout when compressed (`UDZ1` / `UDZ2`):
//! - `[0..4]`: magic `b"UDZ1"` (LZ4) or `b"UDZ2"` (raw Deflate)
//! - `[4..8]`: `u32` little-endian uncompressed `UYB2` byte length
//! - `[8..]`: compressed block bytes

use std::borrow::Cow;

use anyhow::{Context, Result, bail};

pub const UDOC_RAW_MAGIC_V2: &[u8; 4] = b"UYB2";
pub const UDOC_RAW_MAGIC_V3: &[u8; 4] = b"UYB3";
/// Current raw `YBinary` magic (`UYB3`). Use [`is_raw_uyb`] to accept both `UYB3` and legacy `UYB2`.
pub const UDOC_RAW_MAGIC: &[u8; 4] = UDOC_RAW_MAGIC_V3;
pub const UDOC_LZ4_MAGIC: &[u8; 4] = b"UDZ1";
pub const UDOC_DEFLATE_MAGIC: &[u8; 4] = b"UDZ2";
/// Container format version (`1` = raw `UYB2`, `2` = optional `UDZ1` LZ4 envelope,
/// `3` = optional `UDZ2` Deflate envelope for compact desktop standalone documents,
/// `4` = ZIP-archive raw `UYB2` passthrough mode eliminating `DEFLATE(UDZ1)` double-compression,
/// `5` = `UYB3` compact binary payload support).
pub const UDOC_FORMAT_VERSION: u16 = 5;
const HEADER_LEN: usize = 8;
/// Upper bound on a single decompressed `.udoc` payload to guard against corrupt length headers.
const MAX_DECOMPRESSED_UDOC_BYTES: usize = 256 * 1024 * 1024;
/// Theoretical upper bound on LZ4 block expansion (`<= 255x` per length byte, padded to 256x + 64B)
/// so tiny corrupted buffers declaring huge uncompressed lengths fail immediately without OOM.
const LZ4_MAX_EXPANSION_RATIO: usize = 256;
const LZ4_MAX_EXPANSION_SLACK: usize = 64;
/// Initial preallocation cap multiplier for Deflate decoding to avoid allocating `uncompressed_len`
/// upfront on corrupted tiny payloads.
const DEFLATE_PREALLOC_MULTIPLIER: usize = 16;
const DEFLATE_PREALLOC_MIN: usize = 4096;

/// Returns true when `bytes` starts with a raw `UYB3` or legacy `UYB2` binary document header.
#[inline]
pub fn is_raw_uyb(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && (&bytes[..4] == UDOC_RAW_MAGIC_V3 || &bytes[..4] == UDOC_RAW_MAGIC_V2)
}

/// Returns true when `bytes` starts with a raw `UYB3`/`UYB2`, LZ4 `UDZ1`, or Deflate `UDZ2` `.udoc` header.
pub fn is_udoc(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && (is_raw_uyb(bytes) || &bytes[..4] == UDOC_LZ4_MAGIC || &bytes[..4] == UDOC_DEFLATE_MAGIC)
}

fn validate_raw_uyb(uyb: &[u8]) -> Result<u32> {
    if !is_raw_uyb(uyb) {
        bail!("expected UYB3 or UYB2 payload when encoding .udoc");
    }
    uyb.len().try_into().context(".udoc payload exceeds 4 GiB")
}

/// Encodes a `UYB3`/`UYB2` document blob into a `.udoc` container, wrapping it in `UDZ1` LZ4
/// compression whenever the compressed representation is strictly smaller than the raw bytes.
pub fn encode(uyb: &[u8]) -> Result<Vec<u8>> {
    let raw_len = validate_raw_uyb(uyb)?;
    let compressed = lz4_flex::block::compress(uyb);
    if HEADER_LEN.saturating_add(compressed.len()) < uyb.len() {
        let mut out = Vec::with_capacity(HEADER_LEN + compressed.len());
        out.extend_from_slice(UDOC_LZ4_MAGIC);
        out.extend_from_slice(&raw_len.to_le_bytes());
        out.extend_from_slice(&compressed);
        Ok(out)
    } else {
        Ok(uyb.to_vec())
    }
}

/// Encodes a `UYB3`/`UYB2` document blob for storage inside a DEFLATE-compressed archive (such as
/// an Android APK): emits validated raw passthrough so the enclosing ZIP compresses once.
pub fn encode_for_zip_archive(uyb: &[u8]) -> Result<Vec<u8>> {
    let _ = validate_raw_uyb(uyb)?;
    Ok(uyb.to_vec())
}

/// Zero-copy owned variant of [`encode_for_zip_archive`].
pub fn encode_for_zip_archive_owned(uyb: Vec<u8>) -> Result<Vec<u8>> {
    let _ = validate_raw_uyb(&uyb)?;
    Ok(uyb)
}

/// Encodes a `UYB3`/`UYB2` document blob into the most compact `.udoc` representation (`UDZ2`
/// Deflate, `UDZ1` LZ4, or raw passthrough) for desktop standalone builds.
pub fn encode_compact(uyb: &[u8]) -> Result<Vec<u8>> {
    let raw_len = validate_raw_uyb(uyb)?;
    let lz4 = lz4_flex::block::compress(uyb);
    let deflate = if uyb.len() >= 128 {
        use std::io::Write as _;
        let mut enc = flate2::write::DeflateEncoder::new(
            Vec::with_capacity(uyb.len() / 2),
            flate2::Compression::new(6),
        );
        enc.write_all(uyb)?;
        Some(enc.finish()?)
    } else {
        None
    };
    let (magic, body) = match deflate {
        Some(ref d) if d.len() + 16 < lz4.len() => (UDOC_DEFLATE_MAGIC, d.as_slice()),
        _ => (UDOC_LZ4_MAGIC, lz4.as_slice()),
    };
    if HEADER_LEN.saturating_add(body.len()) < uyb.len() {
        let mut out = Vec::with_capacity(HEADER_LEN + body.len());
        out.extend_from_slice(magic);
        out.extend_from_slice(&raw_len.to_le_bytes());
        out.extend_from_slice(body);
        Ok(out)
    } else {
        Ok(uyb.to_vec())
    }
}

pub(crate) fn check_lz4_expansion_bound(
    body_len: usize,
    uncompressed_len: usize,
    label: &str,
) -> Result<()> {
    let max_possible = body_len
        .saturating_mul(LZ4_MAX_EXPANSION_RATIO)
        .saturating_add(LZ4_MAX_EXPANSION_SLACK);
    if uncompressed_len > max_possible {
        bail!(
            "{label} uncompressed size {uncompressed_len} exceeds max possible LZ4 expansion ({max_possible}) for {body_len}-byte input"
        );
    }
    Ok(())
}

/// Decodes a `.udoc` buffer (raw `UYB3`/`UYB2`, LZ4 `UDZ1`, or Deflate `UDZ2`) back into raw
/// `UYB3`/`UYB2` bytes ready for `unbound_scene::decode_documents` or managed `YBinary` readers.
pub fn decode(bytes: &[u8]) -> Result<Vec<u8>> {
    Ok(decode_cow(bytes)?.into_owned())
}

/// Zero-copy owned decode: returns `bytes` unchanged without reallocating or copying when the
/// `.udoc` payload is already raw `UYB3`/`UYB2`, and transparently decompresses `UDZ1`/`UDZ2`.
pub fn decode_owned(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if is_raw_uyb(&bytes) {
        return Ok(bytes);
    }
    decode(&bytes)
}

/// Zero-copy borrowed decode: borrows `bytes` when the `.udoc` payload is already raw
/// `UYB3`/`UYB2`, and allocates only when decompressing `UDZ1` (LZ4) or `UDZ2` (Deflate).
pub fn decode_cow(bytes: &[u8]) -> Result<Cow<'_, [u8]>> {
    if bytes.len() < 4 {
        bail!("truncated .udoc header ({} bytes)", bytes.len());
    }
    if is_raw_uyb(bytes) {
        return Ok(Cow::Borrowed(bytes));
    }
    let is_lz4 = &bytes[..4] == UDOC_LZ4_MAGIC;
    let is_deflate = &bytes[..4] == UDOC_DEFLATE_MAGIC;
    if !is_lz4 && !is_deflate {
        bail!("invalid .udoc magic");
    }
    if bytes.len() < HEADER_LEN {
        bail!("truncated .udoc header ({} bytes)", bytes.len());
    }
    let uncompressed_len = u32::from_le_bytes(bytes[4..8].try_into()?) as usize;
    if uncompressed_len < 4 {
        bail!("invalid .udoc uncompressed size {uncompressed_len}");
    }
    if uncompressed_len > MAX_DECOMPRESSED_UDOC_BYTES {
        bail!(
            ".udoc uncompressed size {uncompressed_len} exceeds limit {MAX_DECOMPRESSED_UDOC_BYTES}"
        );
    }
    let body = &bytes[HEADER_LEN..];
    let decoded = if is_lz4 {
        check_lz4_expansion_bound(body.len(), uncompressed_len, "UDZ1 .udoc")?;
        lz4_flex::block::decompress(body, uncompressed_len)
            .map_err(|e| anyhow::anyhow!("decompressing UDZ1 .udoc payload: {e}"))?
    } else {
        use std::io::Read as _;
        let init_cap = uncompressed_len.min(
            body.len()
                .saturating_mul(DEFLATE_PREALLOC_MULTIPLIER)
                .max(DEFLATE_PREALLOC_MIN),
        );
        let mut out = Vec::with_capacity(init_cap);
        let mut dec = flate2::read::DeflateDecoder::new(body)
            .take((uncompressed_len as u64).saturating_add(1));
        dec.read_to_end(&mut out)
            .context("decompressing UDZ2 .udoc payload")?;
        if out.len() != uncompressed_len {
            bail!(
                "UDZ2 .udoc length mismatch (expected {uncompressed_len}, got {})",
                out.len()
            );
        }
        out
    };
    if !is_raw_uyb(&decoded) {
        bail!("decompressed .udoc payload is not valid UYB3/UYB2");
    }
    Ok(Cow::Owned(decoded))
}

/// Compresses an arbitrary byte slice into a `[magic (4B) | uncompressed_len (u32 LE) | lz4_block]`
/// envelope for compact standalone data bundles.
pub fn compress_lz4_envelope(magic: &[u8; 4], payload: &[u8]) -> Result<Vec<u8>> {
    let raw_len: u32 = payload
        .len()
        .try_into()
        .context("LZ4 envelope payload exceeds 4 GiB")?;
    let compressed = lz4_flex::block::compress(payload);
    let mut out = Vec::with_capacity(HEADER_LEN + compressed.len());
    out.extend_from_slice(magic);
    out.extend_from_slice(&raw_len.to_le_bytes());
    out.extend_from_slice(&compressed);
    Ok(out)
}

/// Decompresses a `[magic (4B) | uncompressed_len (u32 LE) | lz4_block]` envelope written by
/// [`compress_lz4_envelope`], validating magic and `max_bytes`.
pub fn decompress_lz4_envelope(magic: &[u8; 4], bytes: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    if bytes.len() < HEADER_LEN {
        bail!("truncated LZ4 envelope header ({} bytes)", bytes.len());
    }
    if &bytes[..4] != magic {
        bail!("invalid LZ4 envelope magic");
    }
    let uncompressed_len = u32::from_le_bytes(bytes[4..8].try_into()?) as usize;
    if uncompressed_len > max_bytes {
        bail!("LZ4 envelope uncompressed size {uncompressed_len} exceeds limit {max_bytes}");
    }
    let body = &bytes[HEADER_LEN..];
    check_lz4_expansion_bound(body.len(), uncompressed_len, "LZ4 envelope")?;
    lz4_flex::block::decompress(body, uncompressed_len)
        .map_err(|e| anyhow::anyhow!("decompressing LZ4 envelope payload: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udoc_compresses_repetitive_uyb2_and_round_trips() {
        let mut raw = b"UYB2".to_vec();
        for _ in 0..256 {
            raw.extend_from_slice(b"m_LocalPosition\0m_LocalRotation\0m_LocalScale\0Transform\0");
        }
        let encoded = encode(&raw).unwrap();
        assert!(is_udoc(&encoded));
        assert_eq!(&encoded[..4], UDOC_LZ4_MAGIC);
        assert!(
            encoded.len() < raw.len() / 4,
            "expected >4x compression on repetitive UYB2, got {} -> {}",
            raw.len(),
            encoded.len()
        );
        let decoded = decode(&encoded).unwrap();
        assert_eq!(decoded, raw);
    }

    #[test]
    fn udoc_keeps_tiny_uyb2_uncompressed_and_decodes_raw_uyb2() {
        let tiny = b"UYB2\0\0\0\0\0\0\0\0";
        let encoded = encode(tiny).unwrap();
        assert_eq!(encoded, tiny);
        assert!(is_udoc(&encoded));
        assert_eq!(decode(&encoded).unwrap(), tiny);
    }

    #[test]
    fn udoc_rejects_invalid_magic_non_uyb2_and_oversized_headers() {
        assert!(!is_udoc(b"NOPE"));
        assert!(encode(b"NOPE1234").is_err());
        assert!(decode(b"NOPE1234").is_err());
        assert!(decode(b"UDZ1").is_err());

        let mut huge = Vec::new();
        huge.extend_from_slice(UDOC_LZ4_MAGIC);
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        huge.extend_from_slice(&[0u8; 8]);
        assert!(decode(&huge).is_err());

        // Compressed payload that does not start with UYB2 must be rejected.
        let bad_payload = b"NOT_UYB2_DATA_NOT_UYB2_DATA_NOT_UYB2_DATA";
        let comp = lz4_flex::block::compress(bad_payload);
        let mut bad = Vec::new();
        bad.extend_from_slice(UDOC_LZ4_MAGIC);
        bad.extend_from_slice(&(bad_payload.len() as u32).to_le_bytes());
        bad.extend_from_slice(&comp);
        assert!(decode(&bad).is_err());
    }

    #[test]
    fn udoc_compact_deflate_shrinks_beyond_lz4_and_round_trips() {
        let mut raw = b"UYB2".to_vec();
        for i in 0..1024u32 {
            raw.extend_from_slice(
                format!("GameObject_{i:04}\0Transform\0MeshRenderer\0").as_bytes(),
            );
        }
        let lz4 = encode(&raw).unwrap();
        let compact = encode_compact(&raw).unwrap();
        assert!(is_udoc(&compact));
        assert_eq!(&compact[..4], UDOC_DEFLATE_MAGIC);
        assert!(
            compact.len() < lz4.len(),
            "UDZ2 Deflate ({}) should be smaller than UDZ1 LZ4 ({})",
            compact.len(),
            lz4.len()
        );
        assert_eq!(decode(&compact).unwrap(), raw);
    }

    fn deflate6(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::new(6));
        enc.write_all(bytes).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn udoc_zip_archive_eliminates_deflate_lz4_double_compression_and_zero_copy_decodes() {
        // Build a realistic binary UYB2 scene payload (matching `unbound_scene::encode_documents`
        // wire layout: string table + binary doc headers + map/seq/interned/inline-scalar tags).
        let strings = [
            "fileID",
            "x",
            "y",
            "z",
            "w",
            "0",
            "1",
            "m_GameObject",
            "GameObject",
            "Transform",
            "m_Name",
            "m_TagString",
            "Untagged",
            "m_IsActive",
            "m_LocalPosition",
            "m_LocalRotation",
        ];
        let mut raw = b"UYB2".to_vec();
        raw.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        for s in strings {
            raw.extend_from_slice(&(s.len() as u32).to_le_bytes());
            raw.extend_from_slice(s.as_bytes());
        }
        let n_objs = 400usize;
        raw.extend_from_slice(&((n_objs * 2) as u32).to_le_bytes());
        let mut rng = 0x1234_5678_9abc_def0u64;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng as u32
        };
        let push_inline = |out: &mut Vec<u8>, s: &str| {
            out.push(4);
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        };
        let push_intern = |out: &mut Vec<u8>, idx: u32| {
            out.push(1);
            out.extend_from_slice(&idx.to_le_bytes());
        };
        for i in 0..n_objs {
            let go_id = 100_000 + (i as i64) * 10;
            let tr_id = go_id + 1;
            // GameObject doc
            raw.extend_from_slice(&1i32.to_le_bytes());
            raw.extend_from_slice(&go_id.to_le_bytes());
            raw.push(0);
            raw.extend_from_slice(&8u32.to_le_bytes());
            raw.push(3);
            raw.extend_from_slice(&3u32.to_le_bytes());
            raw.extend_from_slice(&10u32.to_le_bytes());
            push_inline(&mut raw, &format!("Prop_{i:04}"));
            raw.extend_from_slice(&11u32.to_le_bytes());
            push_intern(&mut raw, 12);
            raw.extend_from_slice(&13u32.to_le_bytes());
            push_intern(&mut raw, 6);
            // Transform doc with realistic per-instance floats
            raw.extend_from_slice(&4i32.to_le_bytes());
            raw.extend_from_slice(&tr_id.to_le_bytes());
            raw.push(0);
            raw.extend_from_slice(&9u32.to_le_bytes());
            raw.push(3);
            raw.extend_from_slice(&3u32.to_le_bytes());
            raw.extend_from_slice(&7u32.to_le_bytes());
            raw.push(3);
            raw.extend_from_slice(&1u32.to_le_bytes());
            raw.extend_from_slice(&0u32.to_le_bytes());
            push_inline(&mut raw, &go_id.to_string());
            raw.extend_from_slice(&14u32.to_le_bytes());
            raw.push(3);
            raw.extend_from_slice(&3u32.to_le_bytes());
            for (k, scale) in [(1u32, 0.001f32), (2, 0.0005), (3, 0.001)] {
                raw.extend_from_slice(&k.to_le_bytes());
                let v = ((next_u32() % 200_000) as f32 - 100_000.0) * scale;
                push_inline(&mut raw, &format!("{v:.4}"));
            }
            raw.extend_from_slice(&15u32.to_le_bytes());
            raw.push(3);
            raw.extend_from_slice(&4u32.to_le_bytes());
            let ang = (next_u32() % 3600) as f32 * 0.001745329;
            raw.extend_from_slice(&1u32.to_le_bytes());
            push_intern(&mut raw, 5);
            raw.extend_from_slice(&2u32.to_le_bytes());
            push_inline(&mut raw, &format!("{:.6}", (ang * 0.5).sin()));
            raw.extend_from_slice(&3u32.to_le_bytes());
            push_intern(&mut raw, 5);
            raw.extend_from_slice(&4u32.to_le_bytes());
            push_inline(&mut raw, &format!("{:.6}", (ang * 0.5).cos()));
        }

        let udz1_lz4 = encode(&raw).unwrap();
        assert_eq!(&udz1_lz4[..4], UDOC_LZ4_MAGIC);

        let zip_udoc = encode_for_zip_archive(&raw).unwrap();
        assert_eq!(&zip_udoc[..4], UDOC_RAW_MAGIC_V2);
        assert!(is_udoc(&zip_udoc));

        // Measure APK-equivalent ZIP DEFLATE (level 6) on UDZ1 vs raw UYB2 passthrough.
        let apk_deflate_of_udz1 = deflate6(&udz1_lz4).len();
        let apk_deflate_of_raw = deflate6(&zip_udoc).len();
        let stored_udz2 = encode_compact(&raw).unwrap().len();
        assert!(
            apk_deflate_of_raw < apk_deflate_of_udz1 * 92 / 100,
            "ZIP_DEFLATE(raw UYB2) ({apk_deflate_of_raw} B) must beat ZIP_DEFLATE(UDZ1 LZ4) ({apk_deflate_of_udz1} B) by >8% (STORED UDZ2 = {stored_udz2} B)"
        );

        // Zero-copy owned/borrowed decode on raw UYB2 + full backwards compat on UDZ1/UDZ2.
        let owned = encode_for_zip_archive_owned(raw.clone()).unwrap();
        let ptr_before = owned.as_ptr();
        let decoded_owned = decode_owned(owned).unwrap();
        assert_eq!(
            decoded_owned.as_ptr(),
            ptr_before,
            "decode_owned must not reallocate raw UYB2"
        );
        assert_eq!(decoded_owned, raw);

        match decode_cow(&zip_udoc).unwrap() {
            Cow::Borrowed(b) => assert_eq!(b.as_ptr(), zip_udoc.as_ptr()),
            Cow::Owned(_) => panic!("decode_cow must borrow raw UYB2 without copying"),
        }
        assert_eq!(decode(&udz1_lz4).unwrap(), raw);
        assert_eq!(decode(&encode_compact(&raw).unwrap()).unwrap(), raw);
    }

    #[test]
    fn udoc_oom_guards_reject_corrupt_tiny_headers_and_allow_high_ratio_valid_streams() {
        // Tiny UDZ1 claiming 256 MiB must fail immediately via LZ4 expansion bound.
        let mut corrupt_lz4 = Vec::new();
        corrupt_lz4.extend_from_slice(UDOC_LZ4_MAGIC);
        corrupt_lz4.extend_from_slice(&(200 * 1024 * 1024u32).to_le_bytes());
        corrupt_lz4.extend_from_slice(&[0u8; 8]);
        assert!(decode(&corrupt_lz4).is_err());

        // Tiny UDZ2 claiming 200 MiB must fail cleanly without preallocating 200 MiB.
        let mut corrupt_def = Vec::new();
        corrupt_def.extend_from_slice(UDOC_DEFLATE_MAGIC);
        corrupt_def.extend_from_slice(&(200 * 1024 * 1024u32).to_le_bytes());
        corrupt_def.extend_from_slice(&[3u8, 0]); // empty deflate block
        assert!(decode(&corrupt_def).is_err());

        // Tiny LZ4 envelope claiming 100 MiB must also fail immediately.
        let mut corrupt_env = Vec::new();
        corrupt_env.extend_from_slice(b"ENV1");
        corrupt_env.extend_from_slice(&(100 * 1024 * 1024u32).to_le_bytes());
        corrupt_env.extend_from_slice(&[0u8; 8]);
        assert!(decompress_lz4_envelope(b"ENV1", &corrupt_env, 256 * 1024 * 1024).is_err());

        // Control: genuine extreme-ratio 1 MiB all-zero UYB2 payload must still round-trip.
        let mut zeros = vec![0u8; 1024 * 1024];
        zeros[..4].copy_from_slice(UDOC_RAW_MAGIC);
        let lz4_zeros = encode(&zeros).unwrap();
        assert_eq!(decode(&lz4_zeros).unwrap(), zeros);
        let env_zeros = compress_lz4_envelope(b"ENV1", &zeros).unwrap();
        assert_eq!(
            decompress_lz4_envelope(b"ENV1", &env_zeros, 2 * 1024 * 1024).unwrap(),
            zeros
        );
    }
}
