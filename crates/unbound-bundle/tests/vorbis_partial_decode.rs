//! Regression test ensuring `uav_decode` in `native/unbound_vorbis.c` does not discard unread
//! PCM samples when the caller's output buffer (`cap`) is smaller than the decoded block.

unsafe extern "C" {
    fn uav_decoder_new(
        ident: *const u8,
        ident_len: std::ffi::c_int,
        setup: *const u8,
        setup_len: std::ffi::c_int,
    ) -> *mut std::ffi::c_void;
    fn uav_decode(
        decoder: *mut std::ffi::c_void,
        data: *const u8,
        len: std::ffi::c_int,
        out: *mut f32,
        cap: std::ffi::c_int,
    ) -> std::ffi::c_int;
    fn uav_decoder_free(decoder: *mut std::ffi::c_void);
}

/// Extracts complete Ogg packets from a single-stream Ogg byte stream.
fn extract_ogg_packets(ogg: &[u8]) -> Vec<Vec<u8>> {
    let mut packets = Vec::new();
    let mut current = Vec::new();
    let mut pos = 0usize;
    while pos + 27 <= ogg.len() {
        assert_eq!(&ogg[pos..pos + 4], b"OggS");
        let n_segments = ogg[pos + 26] as usize;
        let seg_table = &ogg[pos + 27..pos + 27 + n_segments];
        let mut body_pos = pos + 27 + n_segments;
        for &lacing in seg_table {
            let len = lacing as usize;
            current.extend_from_slice(&ogg[body_pos..body_pos + len]);
            body_pos += len;
            if lacing < 255 {
                packets.push(std::mem::take(&mut current));
            }
        }
        pos = body_pos;
    }
    packets
}

fn decode_with_cap(
    ident: &[u8],
    setup: &[u8],
    packets: &[Vec<u8>],
    channels: usize,
    cap: usize,
) -> Vec<f32> {
    let dec = unsafe {
        uav_decoder_new(
            ident.as_ptr(),
            ident.len() as std::ffi::c_int,
            setup.as_ptr(),
            setup.len() as std::ffi::c_int,
        )
    };
    assert!(!dec.is_null(), "uav_decoder_new failed");
    let mut buf = vec![0.0f32; cap * channels];
    let mut out = Vec::new();
    for pkt in packets {
        let mut n = unsafe {
            uav_decode(
                dec,
                pkt.as_ptr(),
                pkt.len() as std::ffi::c_int,
                buf.as_mut_ptr(),
                cap as std::ffi::c_int,
            )
        };
        assert!(n >= 0, "uav_decode failed on packet");
        out.extend_from_slice(&buf[..n as usize * channels]);
        // Drain any remaining buffered frames when the output buffer filled up.
        while n == cap as std::ffi::c_int {
            n = unsafe {
                uav_decode(
                    dec,
                    std::ptr::null(),
                    0,
                    buf.as_mut_ptr(),
                    cap as std::ffi::c_int,
                )
            };
            assert!(n >= 0, "uav_decode drain failed");
            out.extend_from_slice(&buf[..n as usize * channels]);
        }
    }
    unsafe { uav_decoder_free(dec) };
    out
}

#[test]
fn uav_decode_partial_buffer_preserves_all_samples() {
    let channels = 2usize;
    let sample_rate = 44_100u32;
    let total_frames = 4096usize;
    let mut pcm = Vec::with_capacity(total_frames * channels);
    for i in 0..total_frames {
        let t = i as f32 / sample_rate as f32;
        pcm.push((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.5);
        pcm.push((2.0 * std::f32::consts::PI * 660.0 * t).cos() * 0.5);
    }

    let ogg = unbound_bundle::vorbis::encode_ogg(channels, sample_rate, 0.5, &pcm)
        .expect("encode_ogg failed");
    let packets = extract_ogg_packets(&ogg);
    assert!(
        packets.len() > 5,
        "expected headers + multiple audio packets"
    );
    let ident = &packets[0];
    let setup = &packets[2];
    let audio_packets = &packets[3..];

    let full = decode_with_cap(ident, setup, audio_packets, channels, 8192);
    let partial = decode_with_cap(ident, setup, audio_packets, channels, 17);

    assert!(full.len() > 2000 * channels);
    assert_eq!(
        partial.len(),
        full.len(),
        "partial buffer reads dropped {} samples",
        full.len().saturating_sub(partial.len())
    );
    assert_eq!(partial, full);

    // Invalid argument guards must fail cleanly with -1, while cap == 0 is a valid no-op.
    let dec = unsafe {
        uav_decoder_new(
            ident.as_ptr(),
            ident.len() as i32,
            setup.as_ptr(),
            setup.len() as i32,
        )
    };
    assert!(!dec.is_null());
    let mut dummy = [0.0f32; 4];
    unsafe {
        assert_eq!(
            uav_decode(
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                dummy.as_mut_ptr(),
                1
            ),
            -1
        );
        assert_eq!(
            uav_decode(dec, std::ptr::null(), -1, dummy.as_mut_ptr(), 1),
            -1
        );
        assert_eq!(
            uav_decode(dec, std::ptr::null(), 4, dummy.as_mut_ptr(), 1),
            -1
        );
        assert_eq!(
            uav_decode(dec, std::ptr::null(), 0, dummy.as_mut_ptr(), -1),
            -1
        );
        assert_eq!(
            uav_decode(dec, std::ptr::null(), 0, std::ptr::null_mut(), 1),
            -1
        );
        assert_eq!(
            uav_decode(dec, std::ptr::null(), 0, std::ptr::null_mut(), 0),
            0
        );
        uav_decoder_free(dec);
    }
}
