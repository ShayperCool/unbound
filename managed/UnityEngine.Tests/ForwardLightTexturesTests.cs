using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Built-in pipeline forward/deferred light lookup textures: the 1024x1 16-bit
    /// attenuation LUT and the default spot-light cookie (tests/projects/lighting
    /// `textures_point`, `textures_spot`, `point_range`, `spot`, `shadow_spot`).</summary>
    public sealed class ForwardLightTexturesTests
    {
        [Fact]
        public void AttenuationUsesSixteenBitPrecisionAndExactEndpoints()
        {
            var atten = ForwardLights.Attenuation;
            Assert.NotNull(atten);
            Assert.Equal("Attenuation", atten.name);
            Assert.Equal(1024, atten.width);
            Assert.Equal(1, atten.height);
            Assert.Equal(TextureWrapMode.Clamp, atten.wrapMode);
            Assert.Equal(FilterMode.Bilinear, atten.filterMode);
            Assert.Equal(HideFlags.HideAndDontSave, atten.hideFlags);
            Assert.False(atten.isDataSRGB);

            bool hasR16 = SystemInfo.IsFormatSupported(GraphicsFormat.R16_UNorm, GraphicsFormatUsage.Sample);
            if (hasR16) Assert.Equal(TextureFormat.R16, atten.format);

            var pixels = atten.GetPixels();
            Assert.Equal(1024, pixels.Length);

            // d2 = 0 -> 1.0 exactly.
            Assert.Equal(1f, pixels[0].r, 4);

            // d2 = 512 / 1024 = 0.5 -> 1 / (1 + 12.5) = 1 / 13.5.
            // 16-bit quantization error is <= 1 / 65535 (~1.5e-5), whereas old 8-bit RGBA32 + 0.5-texel
            // shift differed by > 1.5e-3 here.
            float expectedMid = 1f / (1f + 25f * 0.5f);
            Assert.InRange(Mathf.Abs(pixels[512].r - expectedMid), 0f, 1e-4f);

            // Fade zone (d2 >= 0.64): i = 819 -> d2 = 819 / 1024 = 0.7998047.
            float d2Fade = 819f / 1024f;
            float fadeStart = 0.8f * 0.8f;
            float expectedFade = (1f / (1f + 25f * d2Fade)) * (1f - (d2Fade - fadeStart) / (1f - fadeStart));
            Assert.InRange(Mathf.Abs(pixels[819].r - expectedFade), 0f, 1e-4f);

            // Near-zero tail at i = 1022: ~0.000209 (preserved in R16; old 8-bit truncated this to 0).
            if (hasR16) Assert.InRange(pixels[1022].r, 0.00018f, 0.00024f);

            // Final texel i = 1023 is strictly 0.
            Assert.Equal(0f, pixels[1023].r);
        }

        [Fact]
        public void SpotCookieFallsBackCleanlyWithoutNativeHost()
        {
            var cookie = ForwardLights.SpotCookie;
            Assert.NotNull(cookie);
            Assert.Equal("Soft", cookie.name);
            Assert.Equal(TextureWrapMode.Clamp, cookie.wrapMode);
            Assert.Equal(FilterMode.Bilinear, cookie.filterMode);
            Assert.True(cookie.GetPixel(cookie.width / 2, cookie.height / 2).a > 0.95f);
            Assert.Equal(0f, cookie.GetPixel(0, 0).a);
        }
    }
}
