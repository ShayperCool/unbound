#include <cstdint>
#include <cstring>
#define STB_DXT_IMPLEMENTATION
#define STB_DXT_USE_ROUNDING_BIAS
#include "stb_dxt/stb_dxt.h"

static void prepare_opt_table_no_spread_penalty(unsigned char* table,
                                                const unsigned char* expand, int size) {
    for (int i = 0; i < 256; ++i) {
        int best_err = 256;
        for (int mn = 0; mn < size; ++mn) {
            for (int mx = 0; mx < size; ++mx) {
                const int err = abs(stb__Lerp13(expand[mx], expand[mn]) - i);
                if (err < best_err) {
                    table[i * 2 + 0] = static_cast<unsigned char>(mx);
                    table[i * 2 + 1] = static_cast<unsigned char>(mn);
                    best_err = err;
                }
            }
        }
    }
}

extern "C" void unbound_runtime_dxt_init() {
    stb__InitDXT();
    // Unity 6000.0.71f1's runtime DXT constant-colour table minimizes |lerp13(max, min) - i|
    // without stb_dxt v1.04's 3% endpoint-spread penalty (tests/projects/texturecompression
    // compress.flat.rgba.fast and 1x1 constant mips).
    prepare_opt_table_no_spread_penalty(&stb__OMatch5[0][0], stb__Expand5, 32);
    prepare_opt_table_no_spread_penalty(&stb__OMatch6[0][0], stb__Expand6, 64);
}

extern "C" void unbound_runtime_dxt_colour(const uint8_t* pixels, uint8_t* block,
                                          bool high_quality) {
    // The colour routine reads whole pixels. Give it aligned local storage.
    uint32_t aligned[16];
    std::memcpy(aligned, pixels, sizeof(aligned));
    if (!high_quality) {
        // Fast runtime DXT treats constant-RGB blocks as solid regardless of alpha (Unity
        // 6000.0.71f1, tests/projects/texturecompression compress.flat.rgba.fast); high quality
        // keeps per-pixel alpha in stb_dxt's 4-byte constancy check so varying alpha still dithers.
        auto* bytes = reinterpret_cast<unsigned char*>(aligned);
        for (int i = 0; i < 16; ++i)
            bytes[i * 4 + 3] = 0xFF;
    }
    stb__CompressColorBlock(block, reinterpret_cast<unsigned char*>(aligned),
                           high_quality ? STB_DXT_DITHER : STB_DXT_NORMAL);
}
