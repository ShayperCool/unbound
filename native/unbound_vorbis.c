/* The flat API `crates/unbound-assets/src/fsb5.rs` calls over libvorbis (`native/vorbis`): the
 * headers libvorbis' encoder writes for a channel count, rate and quality (FSB5 keeps only the CRC
 * of the setup header), and a decoder fed those headers and then raw audio packets. */
#include <stdlib.h>
#include <string.h>
#include <vorbis/codec.h>
#include <vorbis/vorbisenc.h>
/* libvorbis' own: the encoder's private state, for writing the headers without an analyser. */
#include "codec_internal.h"

/* The identification and setup headers the encoder writes at `quality` (VBR), copied into the
 * caller's buffers; their lengths go to `*ident_len` and `*setup_len`. Returns 0, or -1 when the
 * encoder takes no such mode, -2 when a buffer is too small. The headers depend on the encoder's
 * setup alone: they are written from a DSP state holding only the private state they are kept in,
 * not an analyser (whose tables make most of an encoder's start-up). */
int uav_headers(int channels, long rate, float quality, unsigned char *ident, int ident_cap, int *ident_len,
                unsigned char *setup, int setup_cap, int *setup_len) {
    vorbis_info vi;
    vorbis_comment vc;
    vorbis_dsp_state vd;
    ogg_packet id, comment, code;
    int result = 0;
    vorbis_info_init(&vi);
    if (vorbis_encode_init_vbr(&vi, channels, rate, quality) != 0) {
        vorbis_info_clear(&vi);
        return -1;
    }
    vorbis_comment_init(&vc);
    memset(&vd, 0, sizeof vd);
    vd.vi = &vi;
    vd.backend_state = calloc(1, sizeof(private_state));
    if (!vd.backend_state) {
        vorbis_comment_clear(&vc);
        vorbis_info_clear(&vi);
        return -1;
    }
    if (vorbis_analysis_headerout(&vd, &vc, &id, &comment, &code) != 0) {
        result = -1;
    } else if (id.bytes > ident_cap || code.bytes > setup_cap) {
        result = -2;
    } else {
        memcpy(ident, id.packet, id.bytes);
        memcpy(setup, code.packet, code.bytes);
        *ident_len = (int)id.bytes;
        *setup_len = (int)code.bytes;
    }
    {
        private_state *b = vd.backend_state;
        free(b->header);
        free(b->header1);
        free(b->header2);
        free(b);
    }
    vorbis_comment_clear(&vc);
    vorbis_info_clear(&vi);
    return result;
}

typedef struct {
    vorbis_info vi;
    vorbis_comment vc;
    vorbis_dsp_state vd;
    vorbis_block vb;
    ogg_int64_t packetno;
} uav_decoder;

static int header_in(uav_decoder *d, const unsigned char *data, int len, int bos) {
    ogg_packet p;
    memset(&p, 0, sizeof p);
    p.packet = (unsigned char *)data;
    p.bytes = len;
    p.b_o_s = bos;
    p.packetno = d->packetno++;
    return vorbis_synthesis_headerin(&d->vi, &d->vc, &p);
}

/* A decoder for the stream the headers describe (an empty comment header goes between them), or
 * NULL when libvorbis rejects them. */
void *uav_decoder_new(const unsigned char *ident, int ident_len, const unsigned char *setup, int setup_len) {
    uav_decoder *d = calloc(1, sizeof *d);
    vorbis_comment empty;
    ogg_packet comment;
    int ok;
    if (!d) return NULL;
    vorbis_info_init(&d->vi);
    vorbis_comment_init(&d->vc);
    vorbis_comment_init(&empty);
    ok = header_in(d, ident, ident_len, 1) == 0 && vorbis_commentheader_out(&empty, &comment) == 0;
    if (ok) {
        ok = header_in(d, comment.packet, (int)comment.bytes, 0) == 0;
        ogg_packet_clear(&comment);
    }
    vorbis_comment_clear(&empty);
    ok = ok && header_in(d, setup, setup_len, 0) == 0;
    ok = ok && vorbis_synthesis_init(&d->vd, &d->vi) == 0;
    if (!ok) {
        vorbis_comment_clear(&d->vc);
        vorbis_info_clear(&d->vi);
        free(d);
        return NULL;
    }
    vorbis_block_init(&d->vd, &d->vb);
    return d;
}

/* Decodes an audio packet, writing up to `cap` frames of interleaved samples to `out`. Pass
 * `data == NULL` (or `len == 0`) to drain samples left buffered after a previous call filled
 * `out`. Returns the frames written (0 for the first packet, which only primes the overlap, or
 * when no buffered samples remain), or -1 when the packet does not decode. */
int uav_decode(void *decoder, const unsigned char *data, int len, float *out, int cap) {
    uav_decoder *d = decoder;
    float **pcm;
    int frames, written = 0, channels;
    if (!d || len < 0 || (len > 0 && !data) || cap < 0 || (cap > 0 && !out)) return -1;
    channels = d->vi.channels;
    if (data != NULL && len > 0) {
        ogg_packet p;
        memset(&p, 0, sizeof p);
        p.packet = (unsigned char *)data;
        p.bytes = len;
        p.granulepos = -1;
        p.packetno = d->packetno++;
        if (vorbis_synthesis(&d->vb, &p) != 0 || vorbis_synthesis_blockin(&d->vd, &d->vb) != 0) return -1;
    }
    while (written < cap && (frames = vorbis_synthesis_pcmout(&d->vd, &pcm)) > 0) {
        int take = frames < cap - written ? frames : cap - written;
        for (int i = 0; i < take; i++)
            for (int c = 0; c < channels; c++) out[(written + i) * channels + c] = pcm[c][i];
        written += take;
        vorbis_synthesis_read(&d->vd, take);
    }
    return written;
}

void uav_decoder_free(void *decoder) {
    uav_decoder *d = decoder;
    if (!d) return;
    vorbis_block_clear(&d->vb);
    vorbis_dsp_clear(&d->vd);
    vorbis_comment_clear(&d->vc);
    vorbis_info_clear(&d->vi);
    free(d);
}

void uav_free(void *ptr) {
    free(ptr);
}

typedef struct {
    unsigned char *data;
    size_t len;
    size_t cap;
} uav_byte_buf;

static int uav_buf_append(uav_byte_buf *b, const unsigned char *src, size_t n) {
    if (n == 0) return 0;
    if (b->len + n > b->cap) {
        size_t next = b->cap ? b->cap * 2 : 16384;
        while (next < b->len + n) next *= 2;
        unsigned char *p = realloc(b->data, next);
        if (!p) return -1;
        b->data = p;
        b->cap = next;
    }
    memcpy(b->data + b->len, src, n);
    b->len += n;
    return 0;
}

static int uav_flush_pages(ogg_stream_state *os, uav_byte_buf *out, int force_flush) {
    ogg_page og;
    for (;;) {
        int got = force_flush ? ogg_stream_flush(os, &og) : ogg_stream_pageout(os, &og);
        if (got == 0) break;
        if (uav_buf_append(out, og.header, (size_t)og.header_len) != 0) return -1;
        if (uav_buf_append(out, og.body, (size_t)og.body_len) != 0) return -1;
    }
    return 0;
}

/* Encodes interleaved float PCM (`frames * channels` samples) into a standard Ogg Vorbis stream
 * using libvorbisenc VBR at `quality` (-0.1..=1.0). On success returns 0 and writes a malloc'd
 * buffer to `*out_buf` (free with `uav_free`) and its byte length to `*out_len`. */
int uav_encode_ogg(int channels, long rate, float quality, const float *interleaved_pcm,
                   size_t frames, unsigned char **out_buf, size_t *out_len) {
    vorbis_info vi;
    vorbis_comment vc;
    vorbis_dsp_state vd;
    vorbis_block vb;
    ogg_stream_state os;
    ogg_packet hdr_id, hdr_comm, hdr_code, op;
    uav_byte_buf out = { NULL, 0, 0 };
    int dsp_init = 0, block_init = 0, stream_init = 0;
    int rc = -1;

    if (!out_buf || !out_len || channels <= 0 || rate <= 0) return -1;
    if (frames > 0 && !interleaved_pcm) return -1;
    *out_buf = NULL;
    *out_len = 0;

    if (!(quality >= -0.1f)) quality = -0.1f;
    if (quality > 1.0f) quality = 1.0f;

    vorbis_info_init(&vi);
    vorbis_comment_init(&vc);
    if (vorbis_encode_init_vbr(&vi, channels, rate, quality) != 0) goto cleanup;
    if (vorbis_analysis_init(&vd, &vi) != 0) goto cleanup;
    dsp_init = 1;
    if (vorbis_block_init(&vd, &vb) != 0) goto cleanup;
    block_init = 1;
    /* Deterministic serial number so identical inputs produce identical Ogg bytes for caching. */
    if (ogg_stream_init(&os, 0x554E4244) != 0) goto cleanup;
    stream_init = 1;

    if (vorbis_analysis_headerout(&vd, &vc, &hdr_id, &hdr_comm, &hdr_code) != 0) goto cleanup;
    ogg_stream_packetin(&os, &hdr_id);
    ogg_stream_packetin(&os, &hdr_comm);
    ogg_stream_packetin(&os, &hdr_code);
    if (uav_flush_pages(&os, &out, 1) != 0) goto cleanup;

    size_t pos = 0;
    int eos = 0;
    while (!eos) {
        size_t chunk = frames - pos;
        if (chunk > 4096) chunk = 4096;
        if (chunk > 0) {
            float **buf = vorbis_analysis_buffer(&vd, (int)chunk);
            if (!buf) goto cleanup;
            for (size_t i = 0; i < chunk; i++) {
                const float *frame = interleaved_pcm + (pos + i) * (size_t)channels;
                for (int c = 0; c < channels; c++) {
                    buf[c][i] = frame[c];
                }
            }
            vorbis_analysis_wrote(&vd, (int)chunk);
            pos += chunk;
        } else {
            vorbis_analysis_wrote(&vd, 0);
        }

        while (vorbis_analysis_blockout(&vd, &vb) == 1) {
            vorbis_analysis(&vb, NULL);
            vorbis_bitrate_addblock(&vb);
            while (vorbis_bitrate_flushpacket(&vd, &op)) {
                ogg_stream_packetin(&os, &op);
                if (uav_flush_pages(&os, &out, 0) != 0) goto cleanup;
                if (op.e_o_s) eos = 1;
            }
        }
        if (chunk == 0 && !eos) {
            /* Ensure termination even for 0-frame inputs. */
            if (uav_flush_pages(&os, &out, 1) != 0) goto cleanup;
            eos = 1;
        }
    }
    if (uav_flush_pages(&os, &out, 1) != 0) goto cleanup;

    *out_buf = out.data;
    *out_len = out.len;
    out.data = NULL;
    rc = 0;

cleanup:
    free(out.data);
    if (stream_init) ogg_stream_clear(&os);
    if (block_init) vorbis_block_clear(&vb);
    if (dsp_init) vorbis_dsp_clear(&vd);
    vorbis_comment_clear(&vc);
    vorbis_info_clear(&vi);
    return rc;
}

/* Encodes interleaved float PCM (`frames * channels` samples) into raw FSB5 Vorbis packets
 * (`[u16 LE packet_len][packet_bytes]...`) and returns the libvorbis setup header packet so the
 * caller can compute its CRC32 for the FSB5 `VORBISDATA` chunk. Free both outputs with `uav_free`. */
int uav_encode_fsb5_vorbis(int channels, long rate, float quality, const float *interleaved_pcm,
                           size_t frames, unsigned char **out_setup, size_t *out_setup_len,
                           unsigned char **out_packets, size_t *out_packets_len) {
    vorbis_info vi;
    vorbis_comment vc;
    vorbis_dsp_state vd;
    vorbis_block vb;
    ogg_packet hdr_id, hdr_comm, hdr_code, op;
    uav_byte_buf packets = { NULL, 0, 0 };
    unsigned char *setup_copy = NULL;
    size_t setup_len = 0;
    int dsp_init = 0, block_init = 0;
    int rc = -1;

    if (!out_setup || !out_setup_len || !out_packets || !out_packets_len || channels <= 0 || rate <= 0) {
        return -1;
    }
    if (frames > 0 && !interleaved_pcm) return -1;
    *out_setup = NULL;
    *out_setup_len = 0;
    *out_packets = NULL;
    *out_packets_len = 0;

    if (!(quality >= -0.1f)) quality = -0.1f;
    if (quality > 1.0f) quality = 1.0f;

    vorbis_info_init(&vi);
    vorbis_comment_init(&vc);
    if (vorbis_encode_init_vbr(&vi, channels, rate, quality) != 0) goto cleanup;
    if (vorbis_analysis_init(&vd, &vi) != 0) goto cleanup;
    dsp_init = 1;
    if (vorbis_block_init(&vd, &vb) != 0) goto cleanup;
    block_init = 1;

    if (vorbis_analysis_headerout(&vd, &vc, &hdr_id, &hdr_comm, &hdr_code) != 0) goto cleanup;
    if (hdr_code.bytes <= 0) goto cleanup;
    setup_len = (size_t)hdr_code.bytes;
    setup_copy = malloc(setup_len);
    if (!setup_copy) goto cleanup;
    memcpy(setup_copy, hdr_code.packet, setup_len);

    size_t pos = 0;
    int eos = 0;
    while (!eos) {
        size_t chunk = frames - pos;
        if (chunk > 4096) chunk = 4096;
        if (chunk > 0) {
            float **buf = vorbis_analysis_buffer(&vd, (int)chunk);
            if (!buf) goto cleanup;
            for (size_t i = 0; i < chunk; i++) {
                const float *frame = interleaved_pcm + (pos + i) * (size_t)channels;
                for (int c = 0; c < channels; c++) {
                    buf[c][i] = frame[c];
                }
            }
            vorbis_analysis_wrote(&vd, (int)chunk);
            pos += chunk;
        } else {
            vorbis_analysis_wrote(&vd, 0);
        }

        while (vorbis_analysis_blockout(&vd, &vb) == 1) {
            vorbis_analysis(&vb, NULL);
            vorbis_bitrate_addblock(&vb);
            while (vorbis_bitrate_flushpacket(&vd, &op)) {
                if (op.bytes < 0 || op.bytes > 65535) goto cleanup;
                if (op.bytes > 0) {
                    unsigned char len_le[2];
                    len_le[0] = (unsigned char)(op.bytes & 0xFF);
                    len_le[1] = (unsigned char)((op.bytes >> 8) & 0xFF);
                    if (uav_buf_append(&packets, len_le, 2) != 0) goto cleanup;
                    if (uav_buf_append(&packets, op.packet, (size_t)op.bytes) != 0) goto cleanup;
                }
                if (op.e_o_s) eos = 1;
            }
        }
        if (chunk == 0 && !eos) {
            eos = 1;
        }
    }

    *out_setup = setup_copy;
    *out_setup_len = setup_len;
    *out_packets = packets.data;
    *out_packets_len = packets.len;
    setup_copy = NULL;
    packets.data = NULL;
    rc = 0;

cleanup:
    free(setup_copy);
    free(packets.data);
    if (block_init) vorbis_block_clear(&vb);
    if (dsp_init) vorbis_dsp_clear(&vd);
    vorbis_comment_clear(&vc);
    vorbis_info_clear(&vi);
    return rc;
}

/* Decodes a complete in-memory Ogg Vorbis stream into interleaved float PCM.
 * On success returns 0 and writes a malloc'd float buffer to `*out_pcm` (free with `uav_free`). */
int uav_decode_ogg(const unsigned char *ogg_bytes, size_t ogg_len,
                   int *out_channels, long *out_rate,
                   float **out_pcm, size_t *out_frames) {
    ogg_sync_state oy;
    ogg_stream_state os;
    ogg_page og;
    ogg_packet op;
    vorbis_info vi;
    vorbis_comment vc;
    vorbis_dsp_state vd;
    vorbis_block vb;
    int stream_init = 0, dsp_init = 0, block_init = 0;
    int headers_read = 0;
    float *pcm_out = NULL;
    size_t pcm_frames = 0, pcm_cap_frames = 0;
    int rc = -1;

    if (!ogg_bytes || ogg_len == 0 || !out_channels || !out_rate || !out_pcm || !out_frames) {
        return -1;
    }
    *out_channels = 0;
    *out_rate = 0;
    *out_pcm = NULL;
    *out_frames = 0;

    ogg_sync_init(&oy);
    vorbis_info_init(&vi);
    vorbis_comment_init(&vc);

    int expected_serial = 0;
    size_t offset = 0;
    while (offset < ogg_len) {
        size_t chunk = ogg_len - offset;
        if (chunk > 65536) chunk = 65536;
        char *sync_buf = ogg_sync_buffer(&oy, (long)chunk);
        if (!sync_buf) goto cleanup;
        memcpy(sync_buf, ogg_bytes + offset, chunk);
        if (ogg_sync_wrote(&oy, (long)chunk) != 0) goto cleanup;
        offset += chunk;

        int page_rc;
        while ((page_rc = ogg_sync_pageout(&oy, &og)) != 0) {
            if (page_rc < 0) continue; /* recapture skipped bytes */
            int serial = ogg_page_serialno(&og);
            if (!stream_init) {
                if (ogg_stream_init(&os, serial) != 0) goto cleanup;
                expected_serial = serial;
                stream_init = 1;
            } else if (serial != expected_serial) {
                /* Chained/multiplexed logical stream: fail so caller falls back to full decoder. */
                goto cleanup;
            }
            if (ogg_stream_pagein(&os, &og) != 0) goto cleanup;

            int pkt_rc;
            while ((pkt_rc = ogg_stream_packetout(&os, &op)) != 0) {
                if (pkt_rc < 0) continue; /* gap/recapture */
                if (headers_read < 3) {
                    if (vorbis_synthesis_headerin(&vi, &vc, &op) != 0) goto cleanup;
                    headers_read++;
                    if (headers_read == 3) {
                        if (vi.channels <= 0 || vi.rate <= 0) goto cleanup;
                        if (vorbis_synthesis_init(&vd, &vi) != 0) goto cleanup;
                        dsp_init = 1;
                        if (vorbis_block_init(&vd, &vb) != 0) goto cleanup;
                        block_init = 1;
                    }
                } else {
                    if (vorbis_synthesis(&vb, &op) == 0) {
                        vorbis_synthesis_blockin(&vd, &vb);
                    }
                    float **pcm = NULL;
                    int avail;
                    int ch = vi.channels;
                    while ((avail = vorbis_synthesis_pcmout(&vd, &pcm)) > 0) {
                        size_t need = pcm_frames + (size_t)avail;
                        if (need > pcm_cap_frames) {
                            size_t next = pcm_cap_frames ? pcm_cap_frames * 2 : 16384;
                            while (next < need) next *= 2;
                            float *p = realloc(pcm_out, next * (size_t)ch * sizeof(float));
                            if (!p) goto cleanup;
                            pcm_out = p;
                            pcm_cap_frames = next;
                        }
                        float *dst = pcm_out + pcm_frames * (size_t)ch;
                        for (int i = 0; i < avail; i++) {
                            for (int c = 0; c < ch; c++) {
                                dst[i * ch + c] = pcm[c][i];
                            }
                        }
                        pcm_frames += (size_t)avail;
                        vorbis_synthesis_read(&vd, avail);
                    }
                }
            }
        }
    }

    if (headers_read < 3) goto cleanup;
    *out_channels = vi.channels;
    *out_rate = vi.rate;
    *out_pcm = pcm_out;
    *out_frames = pcm_frames;
    pcm_out = NULL;
    rc = 0;

cleanup:
    free(pcm_out);
    if (block_init) vorbis_block_clear(&vb);
    if (dsp_init) vorbis_dsp_clear(&vd);
    if (stream_init) ogg_stream_clear(&os);
    vorbis_comment_clear(&vc);
    vorbis_info_clear(&vi);
    ogg_sync_clear(&oy);
    return rc;
}
