//! Ogg Vorbis encoder and fast native decoder backed by the bundled `libvorbis`/`libvorbisenc`/
//! `libogg` (`native/vorbis`) and `native/unbound_vorbis.c`.

use anyhow::{Result, bail};

unsafe extern "C" {
    fn uav_free(ptr: *mut std::ffi::c_void);
    fn uav_encode_ogg(
        channels: std::ffi::c_int,
        rate: std::ffi::c_long,
        quality: f32,
        interleaved_pcm: *const f32,
        frames: usize,
        out_buf: *mut *mut u8,
        out_len: *mut usize,
    ) -> std::ffi::c_int;
    fn uav_decode_ogg(
        ogg_bytes: *const u8,
        ogg_len: usize,
        out_channels: *mut std::ffi::c_int,
        out_rate: *mut std::ffi::c_long,
        out_pcm: *mut *mut f32,
        out_frames: *mut usize,
    ) -> std::ffi::c_int;
}

/// Decoded Ogg Vorbis PCM output (interleaved `f32` samples).
#[derive(Debug, Clone)]
pub struct DecodedOgg {
    pub channels: usize,
    pub sample_rate: u32,
    pub frames: usize,
    pub samples: Vec<f32>,
}

/// Maps Unity `AudioImporterSampleSettings.quality` (`0.01..=1.0`, default `1.0`) to libvorbis
/// VBR quality (`-0.1..=0.7`). Unity's `1.0` (100% slider) corresponds to ~224–256 kbps rather
/// than libvorbis `1.0` (~500 kbps), keeping desktop standalone audio compact and transparent.
pub fn unity_quality_to_libvorbis(unity_quality: f32) -> f32 {
    let q = if unity_quality.is_finite() {
        unity_quality.clamp(0.01, 1.0)
    } else {
        0.7
    };
    (-0.1 + 0.8 * q).clamp(-0.1, 0.7)
}

/// Encodes interleaved float PCM (`frames * channels` samples) into a deterministic Ogg Vorbis
/// byte stream using libvorbisenc VBR at `libvorbis_quality` (`-0.1..=1.0`).
pub fn encode_ogg(
    channels: usize,
    sample_rate: u32,
    libvorbis_quality: f32,
    interleaved_pcm: &[f32],
) -> Result<Vec<u8>> {
    if channels == 0 || channels > 255 {
        bail!("unsupported Vorbis channel count {channels}");
    }
    if sample_rate < 8_000 || sample_rate > 192_000 {
        bail!("unsupported Vorbis sample rate {sample_rate}");
    }
    let frames = interleaved_pcm.len() / channels;
    let safe_quality = if libvorbis_quality.is_finite() {
        libvorbis_quality.clamp(-0.1, 1.0)
    } else {
        0.4
    };
    // Sanitize NaN/Inf so libvorbis never sees non-finite floats.
    let mut sanitized: Option<Vec<f32>> = None;
    let ptr = if frames == 0 {
        std::ptr::null()
    } else if interleaved_pcm[..frames * channels]
        .iter()
        .any(|s| !s.is_finite())
    {
        let clean: Vec<f32> = interleaved_pcm[..frames * channels]
            .iter()
            .map(|&s| {
                if s.is_finite() {
                    s.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            })
            .collect();
        sanitized = Some(clean);
        sanitized.as_ref().unwrap().as_ptr()
    } else {
        interleaved_pcm.as_ptr()
    };

    let mut out_ptr: *mut u8 = std::ptr::null_mut();
    let mut out_len: usize = 0;
    let rc = unsafe {
        uav_encode_ogg(
            channels as std::ffi::c_int,
            sample_rate as std::ffi::c_long,
            safe_quality,
            ptr,
            frames,
            &mut out_ptr,
            &mut out_len,
        )
    };
    drop(sanitized);
    if rc != 0 || out_ptr.is_null() || out_len == 0 {
        if !out_ptr.is_null() {
            unsafe { uav_free(out_ptr.cast()) };
        }
        bail!("libvorbisenc failed for {channels} ch @ {sample_rate} Hz (q={libvorbis_quality})");
    }
    let bytes = unsafe { std::slice::from_raw_parts(out_ptr, out_len) }.to_vec();
    unsafe { uav_free(out_ptr.cast()) };
    Ok(bytes)
}

/// Decodes a complete Ogg Vorbis stream into interleaved float PCM using native `libvorbis`.
pub fn decode_ogg(ogg_bytes: &[u8]) -> Result<DecodedOgg> {
    if ogg_bytes.len() < 4 || &ogg_bytes[..4] != b"OggS" {
        bail!("not an Ogg stream");
    }
    let mut channels: std::ffi::c_int = 0;
    let mut rate: std::ffi::c_long = 0;
    let mut pcm_ptr: *mut f32 = std::ptr::null_mut();
    let mut frames: usize = 0;
    let rc = unsafe {
        uav_decode_ogg(
            ogg_bytes.as_ptr(),
            ogg_bytes.len(),
            &mut channels,
            &mut rate,
            &mut pcm_ptr,
            &mut frames,
        )
    };
    if rc != 0 || channels <= 0 || rate <= 0 {
        if !pcm_ptr.is_null() {
            unsafe { uav_free(pcm_ptr.cast()) };
        }
        bail!("libvorbis failed to decode Ogg Vorbis stream");
    }
    let ch = channels as usize;
    let sample_count = frames
        .checked_mul(ch)
        .ok_or_else(|| anyhow::anyhow!("decoded Vorbis sample count overflow"))?;
    let samples = if sample_count == 0 || pcm_ptr.is_null() {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(pcm_ptr, sample_count) }.to_vec()
    };
    if !pcm_ptr.is_null() {
        unsafe { uav_free(pcm_ptr.cast()) };
    }
    Ok(DecodedOgg {
        channels: ch,
        sample_rate: rate as u32,
        frames,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_pcm(channels: usize, rate: u32, frames: usize, freq_hz: f32) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * channels);
        for i in 0..frames {
            let t = i as f32 / rate as f32;
            let s = (2.0 * std::f32::consts::PI * freq_hz * t).sin() * 0.5;
            for c in 0..channels {
                out.push(if c % 2 == 0 { s } else { -s });
            }
        }
        out
    }

    #[test]
    fn ogg_vorbis_roundtrip_stereo_and_mono() {
        for channels in [1usize, 2] {
            let rate = 44_100;
            let frames = 22_050; // 0.5s
            let pcm = sine_pcm(channels, rate, frames, 440.0);
            let q = unity_quality_to_libvorbis(1.0);
            let ogg = encode_ogg(channels, rate, q, &pcm).unwrap();
            assert!(ogg.starts_with(b"OggS"));
            // Significant compression vs 16-bit PCM (frames * channels * 2).
            let pcm16_bytes = frames * channels * 2;
            assert!(
                ogg.len() < pcm16_bytes / 3,
                "expected >3x compression for {channels}ch sine, got {} vs {}",
                ogg.len(),
                pcm16_bytes
            );
            let dec = decode_ogg(&ogg).unwrap();
            assert_eq!(dec.channels, channels);
            assert_eq!(dec.sample_rate, rate);
            assert_eq!(dec.frames, frames);
            // Measure RMS error against input sine wave.
            let mse: f64 = pcm
                .iter()
                .zip(dec.samples.iter())
                .map(|(&a, &b)| {
                    let d = f64::from(a - b);
                    d * d
                })
                .sum::<f64>()
                / pcm.len() as f64;
            let rms = mse.sqrt();
            assert!(rms < 0.02, "high round-trip RMS error: {rms}");
        }
    }

    #[test]
    fn quality_setting_changes_encoded_size() {
        let rate = 48_000;
        let frames = 48_000;
        // Multi-harmonic signal so bitrate scales noticeably with quality.
        let mut pcm = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / rate as f32;
            let s = 0.25 * (2.0 * std::f32::consts::PI * 330.0 * t).sin()
                + 0.20 * (2.0 * std::f32::consts::PI * 1247.0 * t).sin()
                + 0.15 * (2.0 * std::f32::consts::PI * 4891.0 * t).sin()
                + 0.10 * ((i.wrapping_mul(2654435761) >> 24) as f32 / 128.0 - 1.0);
            pcm.push(s);
            pcm.push(s * 0.8);
        }
        let low = encode_ogg(2, rate, unity_quality_to_libvorbis(0.1), &pcm).unwrap();
        let high = encode_ogg(2, rate, unity_quality_to_libvorbis(1.0), &pcm).unwrap();
        assert!(
            low.len() < high.len(),
            "low quality ({}) should be smaller than high quality ({})",
            low.len(),
            high.len()
        );
    }

    #[test]
    fn encodes_deterministic_and_handles_edge_cases() {
        let mut pcm = sine_pcm(1, 44_100, 2048, 880.0);
        pcm[10] = f32::NAN;
        pcm[11] = f32::INFINITY;
        let a = encode_ogg(1, 44_100, 0.4, &pcm).unwrap();
        let b = encode_ogg(1, 44_100, 0.4, &pcm).unwrap();
        assert_eq!(a, b, "encoded Ogg bytes must be deterministic for caching");
        let dec = decode_ogg(&a).unwrap();
        assert_eq!(dec.frames, 2048);
        assert!(dec.samples.iter().all(|s| s.is_finite()));

        assert!(encode_ogg(0, 44_100, 0.4, &[]).is_err());
        assert!(decode_ogg(b"not ogg data").is_err());
        // NaN quality is sanitized instead of failing C validation.
        let nan_q = encode_ogg(1, 44_100, f32::NAN, &pcm).unwrap();
        assert_eq!(decode_ogg(&nan_q).unwrap().frames, 2048);
        // Chained Ogg streams with a valid second logical serial must return Err so callers fall
        // back to the full decoder instead of silently truncating.
        let mut second = a.clone();
        let seg_count = second[26] as usize;
        let body_len: usize = second[27..27 + seg_count]
            .iter()
            .map(|&b| usize::from(b))
            .sum();
        let page0_len = 27 + seg_count + body_len;
        second[14] ^= 0xFF;
        second[22..26].fill(0);
        let mut crc = 0u32;
        for &byte in &second[..page0_len] {
            crc ^= u32::from(byte) << 24;
            for _ in 0..8 {
                crc = if (crc & 0x8000_0000) != 0 {
                    (crc << 1) ^ 0x04C1_1DB7
                } else {
                    crc << 1
                };
            }
        }
        second[22..26].copy_from_slice(&crc.to_le_bytes());
        let mut chained = a.clone();
        chained.extend_from_slice(&second[..page0_len]);
        assert!(
            decode_ogg(&chained).is_err(),
            "chained Ogg stream with a second serial number must return Err"
        );
    }
}
