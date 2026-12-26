//! Block compression and decompression primitives for UnityFS AssetBundle archives
//! (uncompressed, LZMA1, LZ4, and optional LZ4HC).

use anyhow::{Result, bail};

/// Decompresses an LZMA1 UnityFS block (`[5-byte props][raw stream]`) directly into `dst`.
#[cfg(feature = "native-lzma")]
fn decompress_lzma_into(data: &[u8], dst: &mut [u8]) -> Result<()> {
    use liblzma::stream::{Action, Status, Stream};

    if data.len() < 5 {
        bail!("an LZMA block does not decompress: truncated properties header");
    }
    let mut header = [0u8; 13];
    header[..5].copy_from_slice(&data[..5]);
    header[5..13].copy_from_slice(&(dst.len() as u64).to_le_bytes());

    let mut stream = Stream::new_lzma_decoder(u64::MAX)
        .map_err(|e| anyhow::anyhow!("an LZMA block does not decompress: {e}"))?;

    let mut hdr_pos = 0usize;
    let mut out_pos = 0usize;
    let mut dummy = [0u8; 1];
    while hdr_pos < header.len() {
        let before_in = stream.total_in();
        let before_out = stream.total_out();
        let out_slice: &mut [u8] = if dst.is_empty() {
            &mut dummy
        } else {
            &mut dst[out_pos..]
        };
        let status = stream
            .process(&header[hdr_pos..], out_slice, Action::Run)
            .map_err(|e| anyhow::anyhow!("an LZMA block does not decompress: {e}"))?;
        let consumed = (stream.total_in() - before_in) as usize;
        let produced = (stream.total_out() - before_out) as usize;
        hdr_pos += consumed;
        out_pos += produced;
        if status == Status::StreamEnd {
            if out_pos == dst.len() {
                return Ok(());
            }
            break;
        }
        if consumed == 0 && produced == 0 {
            bail!("an LZMA block does not decompress: stalled reading header");
        }
    }
    if dst.is_empty() {
        return Ok(());
    }

    let payload = &data[5..];
    let mut in_pos = 0usize;
    loop {
        let before_in = stream.total_in();
        let before_out = stream.total_out();
        let action = if in_pos >= payload.len() {
            Action::Finish
        } else {
            Action::Run
        };
        let status = stream
            .process(&payload[in_pos..], &mut dst[out_pos..], action)
            .map_err(|e| anyhow::anyhow!("an LZMA block does not decompress: {e}"))?;
        let consumed = (stream.total_in() - before_in) as usize;
        let produced = (stream.total_out() - before_out) as usize;
        in_pos += consumed;
        out_pos += produced;
        if status == Status::StreamEnd {
            break;
        }
        if out_pos == dst.len() {
            if consumed == 0 {
                break;
            }
            continue;
        }
        if consumed == 0 && produced == 0 {
            bail!(
                "an LZMA block does not decompress: truncated stream ({out_pos} of {} bytes decoded)",
                dst.len()
            );
        }
    }
    if out_pos != dst.len() {
        bail!(
            "an LZMA block does not decompress: expected {} bytes, got {out_pos}",
            dst.len()
        );
    }
    Ok(())
}

/// Pure-Rust LZMA1 UnityFS block fallback when `native-lzma` is disabled (lightweight/mobile builds).
#[cfg(not(feature = "native-lzma"))]
fn decompress_lzma_into(data: &[u8], dst: &mut [u8]) -> Result<()> {
    let mut out = Vec::with_capacity(dst.len());
    let options = lzma_rs::decompress::Options {
        unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(Some(dst.len() as u64)),
        ..Default::default()
    };
    lzma_rs::lzma_decompress_with_options(&mut std::io::Cursor::new(data), &mut out, &options)
        .map_err(|e| anyhow::anyhow!("an LZMA block does not decompress: {e}"))?;
    if out.len() != dst.len() {
        bail!(
            "an LZMA block does not decompress: expected {} bytes, got {}",
            dst.len(),
            out.len()
        );
    }
    dst.copy_from_slice(&out);
    Ok(())
}

/// Decompresses a block by its compression (the low six flag bits: 0 none, 1 LZMA, 2 LZ4, 3 LZ4HC)
/// directly into `dst` (which must have length equal to the block's uncompressed size).
pub(super) fn decompress_into(data: &[u8], compression: u32, dst: &mut [u8]) -> Result<()> {
    match compression {
        0 => {
            if data.len() != dst.len() {
                bail!(
                    "an uncompressed block has {} stored bytes, expected {}",
                    data.len(),
                    dst.len()
                );
            }
            dst.copy_from_slice(data);
            Ok(())
        }
        1 => decompress_lzma_into(data, dst),
        2 | 3 => {
            let written = lz4_flex::block::decompress_into(data, dst)
                .map_err(|e| anyhow::anyhow!("an LZ4 block does not decompress: {e}"))?;
            if written != dst.len() {
                bail!(
                    "an LZ4 block decompressed to {written} bytes, expected {}",
                    dst.len()
                );
            }
            Ok(())
        }
        other => bail!("blocks compressed with method {other} are not supported"),
    }
}

/// Decompresses a block into a newly allocated `Vec<u8>`.
pub(super) fn decompress(data: &[u8], compression: u32, size: usize) -> Result<Vec<u8>> {
    if compression == 0 {
        if data.len() != size {
            bail!(
                "an uncompressed block has {} stored bytes, expected {size}",
                data.len()
            );
        }
        return Ok(data.to_vec());
    }
    let mut out = vec![0u8; size];
    decompress_into(data, compression, &mut out)?;
    Ok(out)
}

/// Compresses `data` as a UnityFS LZMA1 block (`[5-byte props][raw LZMA1 stream]`, without the
/// 8-byte LZMA_ALONE size header). Uses C `liblzma` (preset 5, 4 MiB dictionary) when
/// `native-lzma` is enabled, falling back to `lzma-rs` otherwise.
#[cfg(feature = "native-lzma")]
pub(crate) fn compress_lzma(data: &[u8]) -> Result<Vec<u8>> {
    use liblzma::stream::{Action, LzmaOptions, Status, Stream};

    // Cap dictionary at 4 MiB (and at data length for small bundles) so LZMA ratio stays high
    // across large serialized files without allocating 4 MiB on small bundles during mobile decode.
    const DICT_BYTES: u32 = 4 * 1024 * 1024;
    let mut opts = LzmaOptions::new_preset(5)
        .map_err(|e| anyhow::anyhow!("LZMA preset initialization failed: {e}"))?;
    opts.dict_size(data.len().clamp(4096, DICT_BYTES as usize) as u32);
    let mut stream = Stream::new_lzma_encoder(&opts)
        .map_err(|e| anyhow::anyhow!("LZMA encoder initialization failed: {e}"))?;

    let mut alone = Vec::with_capacity(data.len().min(64 * 1024) + 64);
    let mut buf = [0u8; 64 * 1024];
    let mut in_pos = 0usize;
    loop {
        let before_in = stream.total_in();
        let before_out = stream.total_out();
        let action = if in_pos >= data.len() {
            Action::Finish
        } else {
            Action::Run
        };
        let status = stream
            .process(&data[in_pos..], &mut buf, action)
            .map_err(|e| anyhow::anyhow!("LZMA bundle compression failed: {e}"))?;
        let consumed = (stream.total_in() - before_in) as usize;
        let produced = (stream.total_out() - before_out) as usize;
        in_pos += consumed;
        alone.extend_from_slice(&buf[..produced]);
        if status == Status::StreamEnd {
            break;
        }
        if consumed == 0 && produced == 0 {
            bail!("LZMA bundle compression stalled");
        }
    }
    if alone.len() < 13 {
        bail!(
            "LZMA bundle compression produced truncated header ({} bytes)",
            alone.len()
        );
    }
    let mut unity_lzma = Vec::with_capacity(alone.len() - 8);
    unity_lzma.extend_from_slice(&alone[..5]);
    unity_lzma.extend_from_slice(&alone[13..]);
    Ok(unity_lzma)
}

#[cfg(not(feature = "native-lzma"))]
pub(crate) fn compress_lzma(data: &[u8]) -> Result<Vec<u8>> {
    let mut alone = Vec::new();
    lzma_rs::lzma_compress(&mut std::io::Cursor::new(data), &mut alone)
        .map_err(|e| anyhow::anyhow!("LZMA bundle compression failed: {e}"))?;
    if alone.len() < 13 {
        bail!(
            "LZMA bundle compression produced truncated header ({} bytes)",
            alone.len()
        );
    }
    let mut unity_lzma = Vec::with_capacity(alone.len() - 8);
    unity_lzma.extend_from_slice(&alone[..5]);
    unity_lzma.extend_from_slice(&alone[13..]);
    Ok(unity_lzma)
}

pub(crate) fn compress_lz4_chunk(chunk: &[u8], hc: bool) -> Vec<u8> {
    #[cfg(feature = "lz4-hc")]
    if hc && let Ok(len) = i32::try_from(chunk.len()) {
        let bound = unsafe { lz4_sys::LZ4_compressBound(len) };
        if bound > 0 {
            let mut out = vec![0u8; bound as usize];
            let written = unsafe {
                lz4_sys::LZ4_compress_HC(
                    chunk.as_ptr() as *const std::ffi::c_char,
                    out.as_mut_ptr() as *mut std::ffi::c_char,
                    len,
                    bound,
                    9,
                )
            };
            if written > 0 {
                out.truncate(written as usize);
                return out;
            }
        }
    }
    #[cfg(not(feature = "lz4-hc"))]
    let _ = hc;
    lz4_flex::block::compress(chunk)
}
