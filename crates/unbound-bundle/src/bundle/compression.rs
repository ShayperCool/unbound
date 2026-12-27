//! Block compression and decompression primitives for UnityFS AssetBundle archives
//! (uncompressed, LZMA1, LZ4, and optional LZ4HC).

use std::io::{Read, Write};

use anyhow::{Result, bail};

/// Streaming scratch buffer size (64 KiB) for incremental LZMA decompression and CRC checks.
const LZMA_STREAM_BUF_BYTES: usize = 64 * 1024;

#[cfg(not(feature = "native-lzma"))]
struct SliceWriter<'a> {
    dst: &'a mut [u8],
    pos: usize,
}

#[cfg(not(feature = "native-lzma"))]
impl Write for SliceWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let end = self.pos.checked_add(buf.len()).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "LZMA output size overflow")
        })?;
        if end > self.dst.len() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "LZMA output exceeded expected block size",
            ));
        }
        self.dst[self.pos..end].copy_from_slice(buf);
        self.pos = end;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct RangeWriter<'a> {
    start: usize,
    end: usize,
    pos: usize,
    stop_at_end: bool,
    dst: &'a mut [u8],
}

impl Write for RangeWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let chunk_start = self.pos;
        let chunk_end = chunk_start.checked_add(buf.len()).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "LZMA output size overflow")
        })?;
        let copy_start = chunk_start.max(self.start);
        let copy_end = chunk_end.min(self.end);
        if copy_start < copy_end {
            let src_off = copy_start - chunk_start;
            let dst_off = copy_start - self.start;
            let len = copy_end - copy_start;
            self.dst[dst_off..dst_off + len].copy_from_slice(&buf[src_off..src_off + len]);
        }
        self.pos = chunk_end;
        if self.stop_at_end && self.pos >= self.end {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "LZMA range complete",
            ));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(not(feature = "native-lzma"))]
struct CountingWriter<'a, W: Write> {
    inner: &'a mut W,
    written: usize,
}

#[cfg(not(feature = "native-lzma"))]
impl<W: Write> Write for CountingWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write_all(buf)?;
        self.written = self.written.saturating_add(buf.len());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Streams `unpacked_size` decompressed bytes from a UnityFS LZMA1 reader
/// (`[5-byte props][raw LZMA1 stream]`) directly into `writer` using a bounded 64 KiB scratch
/// buffer, without materializing the entire uncompressed block in RAM.
#[cfg(feature = "native-lzma")]
pub(super) fn stream_lzma_from_reader(
    reader: &mut impl Read,
    unpacked_size: usize,
    writer: &mut impl Write,
) -> Result<()> {
    stream_lzma_prefix(reader, unpacked_size, unpacked_size, writer)
}

#[cfg(feature = "native-lzma")]
fn stream_lzma_prefix(
    reader: &mut impl Read,
    block_uncompressed_size: usize,
    stop_at: usize,
    writer: &mut impl Write,
) -> Result<()> {
    use liblzma::stream::{Action, Status, Stream};

    let mut props = [0u8; 5];
    reader.read_exact(&mut props).map_err(|_| {
        anyhow::anyhow!("an LZMA block does not decompress: truncated properties header")
    })?;
    if stop_at == 0 {
        return Ok(());
    }

    let mut header = [0u8; 13];
    header[..5].copy_from_slice(&props);
    header[5..13].copy_from_slice(&(block_uncompressed_size as u64).to_le_bytes());

    let mut stream = Stream::new_lzma_decoder(u64::MAX)
        .map_err(|e| anyhow::anyhow!("an LZMA block does not decompress: {e}"))?;

    let mut out_buf = vec![0u8; stop_at.min(LZMA_STREAM_BUF_BYTES)];
    let mut total_produced = 0usize;
    let mut hdr_pos = 0usize;
    while hdr_pos < header.len() {
        let remaining = stop_at - total_produced;
        if remaining == 0 {
            return Ok(());
        }
        let out_cap = remaining.min(out_buf.len());
        let before_in = stream.total_in();
        let before_out = stream.total_out();
        let status = stream
            .process(&header[hdr_pos..], &mut out_buf[..out_cap], Action::Run)
            .map_err(|e| anyhow::anyhow!("an LZMA block does not decompress: {e}"))?;
        let consumed = (stream.total_in() - before_in) as usize;
        let produced = (stream.total_out() - before_out) as usize;
        hdr_pos += consumed;
        if produced > 0 {
            writer
                .write_all(&out_buf[..produced])
                .map_err(|e| anyhow::anyhow!("an LZMA block output write failed: {e}"))?;
            total_produced += produced;
        }
        if total_produced == stop_at {
            return Ok(());
        }
        if status == Status::StreamEnd {
            break;
        }
        if consumed == 0 && produced == 0 {
            bail!("an LZMA block does not decompress: stalled reading header");
        }
    }

    let mut in_buf = vec![0u8; LZMA_STREAM_BUF_BYTES];
    let mut in_pos = 0usize;
    let mut in_len = 0usize;
    let mut eof = false;
    loop {
        if total_produced == stop_at {
            return Ok(());
        }
        if in_pos >= in_len && !eof {
            in_pos = 0;
            in_len = loop {
                match reader.read(&mut in_buf) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(anyhow::anyhow!("an LZMA block read failed: {e}")),
                }
            };
            if in_len == 0 {
                eof = true;
            }
        }
        let remaining = stop_at - total_produced;
        let out_cap = remaining.min(out_buf.len());
        let action = if eof { Action::Finish } else { Action::Run };
        let before_in = stream.total_in();
        let before_out = stream.total_out();
        let status = stream
            .process(&in_buf[in_pos..in_len], &mut out_buf[..out_cap], action)
            .map_err(|e| anyhow::anyhow!("an LZMA block does not decompress: {e}"))?;
        let consumed = (stream.total_in() - before_in) as usize;
        let produced = (stream.total_out() - before_out) as usize;
        in_pos += consumed;
        if produced > 0 {
            writer
                .write_all(&out_buf[..produced])
                .map_err(|e| anyhow::anyhow!("an LZMA block output write failed: {e}"))?;
            total_produced += produced;
        }
        if total_produced == stop_at {
            return Ok(());
        }
        if status == Status::StreamEnd {
            break;
        }
        if consumed == 0 && produced == 0 {
            bail!(
                "an LZMA block does not decompress: truncated stream ({total_produced} of {stop_at} bytes decoded)"
            );
        }
    }
    if total_produced != stop_at {
        bail!("an LZMA block does not decompress: expected {stop_at} bytes, got {total_produced}");
    }
    Ok(())
}

/// Pure-Rust streaming LZMA1 UnityFS decoder when `native-lzma` is disabled (mobile builds).
#[cfg(not(feature = "native-lzma"))]
pub(super) fn stream_lzma_from_reader(
    reader: &mut impl Read,
    unpacked_size: usize,
    writer: &mut impl Write,
) -> Result<()> {
    let mut props = [0u8; 5];
    reader.read_exact(&mut props).map_err(|_| {
        anyhow::anyhow!("an LZMA block does not decompress: truncated properties header")
    })?;
    if unpacked_size == 0 {
        return Ok(());
    }
    let chained = std::io::Cursor::new(props).chain(reader);
    let mut buffered = std::io::BufReader::with_capacity(LZMA_STREAM_BUF_BYTES, chained);
    let mut counting = CountingWriter {
        inner: writer,
        written: 0,
    };
    let options = lzma_rs::decompress::Options {
        unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(Some(unpacked_size as u64)),
        ..Default::default()
    };
    lzma_rs::lzma_decompress_with_options(&mut buffered, &mut counting, &options)
        .map_err(|e| anyhow::anyhow!("an LZMA block does not decompress: {e}"))?;
    if counting.written != unpacked_size {
        bail!(
            "an LZMA block does not decompress: expected {unpacked_size} bytes, got {}",
            counting.written
        );
    }
    Ok(())
}

/// Streams a UnityFS LZMA1 block up to `start + dst.len()`, discarding bytes before `start` and
/// copying only `start..start + dst.len()` into `dst`.
pub(crate) fn decompress_lzma_range(
    reader: &mut impl Read,
    block_uncompressed_size: usize,
    start: usize,
    dst: &mut [u8],
) -> Result<()> {
    let end = start
        .checked_add(dst.len())
        .filter(|&e| e <= block_uncompressed_size)
        .ok_or_else(|| anyhow::anyhow!("LZMA slice out of range"))?;
    if dst.is_empty() {
        return Ok(());
    }
    #[cfg(feature = "native-lzma")]
    {
        let mut range_writer = RangeWriter {
            start,
            end,
            pos: 0,
            stop_at_end: false,
            dst,
        };
        stream_lzma_prefix(reader, block_uncompressed_size, end, &mut range_writer)
    }
    #[cfg(not(feature = "native-lzma"))]
    {
        let mut props = [0u8; 5];
        reader.read_exact(&mut props).map_err(|_| {
            anyhow::anyhow!("an LZMA block does not decompress: truncated properties header")
        })?;
        let chained = std::io::Cursor::new(props).chain(reader);
        let mut buffered = std::io::BufReader::with_capacity(LZMA_STREAM_BUF_BYTES, chained);
        let mut range_writer = RangeWriter {
            start,
            end,
            pos: 0,
            stop_at_end: end < block_uncompressed_size,
            dst,
        };
        let options = lzma_rs::decompress::Options {
            unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(Some(
                block_uncompressed_size as u64,
            )),
            ..Default::default()
        };
        match lzma_rs::lzma_decompress_with_options(&mut buffered, &mut range_writer, &options) {
            Ok(()) => {
                if range_writer.pos < end {
                    bail!(
                        "an LZMA block does not decompress: expected at least {end} bytes, got {}",
                        range_writer.pos
                    );
                }
                Ok(())
            }
            Err(lzma_rs::error::Error::IoError(e))
                if e.kind() == std::io::ErrorKind::BrokenPipe && range_writer.pos >= end =>
            {
                Ok(())
            }
            Err(e) => bail!("an LZMA block does not decompress: {e}"),
        }
    }
}

/// Decompresses an LZMA1 UnityFS block (`[5-byte props][raw stream]`) directly into `dst`.
#[cfg(feature = "native-lzma")]
pub(crate) fn decompress_lzma_into(data: &[u8], dst: &mut [u8]) -> Result<()> {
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
/// Writes directly into `dst` without allocating a duplicate uncompressed `Vec<u8>`.
#[cfg(not(feature = "native-lzma"))]
pub(crate) fn decompress_lzma_into(data: &[u8], dst: &mut [u8]) -> Result<()> {
    if data.len() < 5 {
        bail!("an LZMA block does not decompress: truncated properties header");
    }
    let expected = dst.len();
    let mut writer = SliceWriter { dst, pos: 0 };
    let options = lzma_rs::decompress::Options {
        unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(Some(expected as u64)),
        ..Default::default()
    };
    lzma_rs::lzma_decompress_with_options(&mut std::io::Cursor::new(data), &mut writer, &options)
        .map_err(|e| anyhow::anyhow!("an LZMA block does not decompress: {e}"))?;
    if writer.pos != expected {
        bail!(
            "an LZMA block does not decompress: expected {expected} bytes, got {}",
            writer.pos
        );
    }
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
/// 8-byte LZMA_ALONE size header). Uses C `liblzma` (preset 5, up to 4 MiB dictionary) when
/// `native-lzma` is enabled, falling back to `lzma-rs` otherwise.
#[cfg(feature = "native-lzma")]
pub(crate) fn compress_lzma(data: &[u8]) -> Result<Vec<u8>> {
    compress_lzma_with_dict(data, 4 * 1024 * 1024, 5)
}

/// Compresses `data` as a UnityFS LZMA1 block with an explicit maximum dictionary size and preset.
#[cfg(feature = "native-lzma")]
pub(crate) fn compress_lzma_with_dict(
    data: &[u8],
    max_dict_bytes: u32,
    preset: u32,
) -> Result<Vec<u8>> {
    use liblzma::stream::{Action, LzmaOptions, Status, Stream};

    let mut opts = LzmaOptions::new_preset(preset)
        .map_err(|e| anyhow::anyhow!("LZMA preset initialization failed: {e}"))?;
    opts.dict_size(data.len().clamp(4096, max_dict_bytes.max(4096) as usize) as u32);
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
    compress_lzma_with_dict(data, 4 * 1024 * 1024, 5)
}

#[cfg(not(feature = "native-lzma"))]
pub(crate) fn compress_lzma_with_dict(
    data: &[u8],
    _max_dict_bytes: u32,
    _preset: u32,
) -> Result<Vec<u8>> {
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
