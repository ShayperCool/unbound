using System;
using System.Collections.Generic;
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
        sealed class CapturingLogHandler : ILogHandler
        {
            readonly ILogHandler m_Inner;
            public readonly List<(LogType Type, string Message)> Logs = new List<(LogType, string)>();

            public CapturingLogHandler(ILogHandler inner) => m_Inner = inner;

            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                Logs.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
                m_Inner.LogFormat(logType, context, format, args);
            }

            public void LogException(Exception exception, Object context)
            {
                Logs.Add((LogType.Exception, exception.Message));
                m_Inner.LogException(exception, context);
            }
        }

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

            bool hasR16 = SystemInfo.IsFormatSupported(GraphicsFormat.R16_UNorm, GraphicsFormatUsage.Sample | GraphicsFormatUsage.Linear);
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
        public void SpotCookieUpgradesPreNativeFallbackAndDestroysOldFallback()
        {
            ForwardLights.ResetSpotCookieForTests();
            Texture2D builtin = null;
            try
            {
                int calls = 0;
                var fallback = ForwardLights.ResolveSpotCookie(false, (out bool registered) =>
                {
                    calls++;
                    registered = true;
                    return null;
                });
                Assert.NotNull(fallback);
                Assert.Equal(0, calls);
                Assert.Equal("Soft", fallback.name);
                Assert.Equal(TextureWrapMode.Clamp, fallback.wrapMode);
                Assert.Equal(FilterMode.Bilinear, fallback.filterMode);
                Assert.True(fallback.GetPixel(fallback.width / 2, fallback.height / 2).a > 0.95f);
                Assert.Equal(0f, fallback.GetPixel(0, 0).a);

                // Subsequent headless reads hit the cached fallback without calling the loader.
                Assert.Same(fallback, ForwardLights.ResolveSpotCookie(false, (out bool registered) =>
                {
                    calls++;
                    registered = true;
                    return null;
                }));
                Assert.Equal(0, calls);

                // Once the native host is ready, live resolution replaces and destroys the procedural fallback.
                builtin = new Texture2D(128, 128, TextureFormat.Alpha8, true, true) { name = "Soft" };
                var resolved = ForwardLights.ResolveSpotCookie(true, (out bool registered) =>
                {
                    calls++;
                    registered = true;
                    return builtin;
                });
                Assert.Same(builtin, resolved);
                Assert.Equal(1, calls);
                Assert.True(fallback == null);

                // Subsequent live reads hit the cached built-in texture without re-invoking the loader.
                Assert.Same(builtin, ForwardLights.ResolveSpotCookie(true, (out bool registered) =>
                {
                    calls++;
                    registered = true;
                    return builtin;
                }));
                Assert.Equal(1, calls);
            }
            finally
            {
                ForwardLights.ResetSpotCookieForTests();
                if (builtin != null) Object.DestroyImmediate(builtin);
            }
        }

        [Fact]
        public void SpotCookieLogsOnceAndCachesFallbackWhenMissingFromProfile()
        {
            ForwardLights.ResetSpotCookieForTests();
            var prev = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler(prev);
            Debug.unityLogger.logHandler = capture;
            try
            {
                int calls = 0;
                Texture2D Loader(out bool registered)
                {
                    calls++;
                    registered = false;
                    return null;
                }

                var first = ForwardLights.ResolveSpotCookie(true, Loader);
                var second = ForwardLights.ResolveSpotCookie(true, Loader);
                var third = ForwardLights.ResolveSpotCookie(true, Loader);

                Assert.NotNull(first);
                Assert.Same(first, second);
                Assert.Same(first, third);
                Assert.Equal(1, calls);

                var warnings = capture.Logs.FindAll(l => l.Type == LogType.Warning && l.Message.Contains("Soft.psd", StringComparison.Ordinal));
                Assert.Single(warnings);
                Assert.Contains("not registered", warnings[0].Message, StringComparison.Ordinal);
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
                ForwardLights.ResetSpotCookieForTests();
            }
        }

        [Fact]
        public void SpotCookieLogsOnceAndCachesFallbackWhenResolveReturnsNull()
        {
            ForwardLights.ResetSpotCookieForTests();
            var prev = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler(prev);
            Debug.unityLogger.logHandler = capture;
            try
            {
                int calls = 0;
                Texture2D Loader(out bool registered)
                {
                    calls++;
                    registered = true;
                    return null;
                }

                var first = ForwardLights.ResolveSpotCookie(true, Loader);
                var second = ForwardLights.ResolveSpotCookie(true, Loader);
                var third = ForwardLights.ResolveSpotCookie(true, Loader);

                Assert.NotNull(first);
                Assert.Same(first, second);
                Assert.Same(first, third);
                Assert.Equal(1, calls);

                var warnings = capture.Logs.FindAll(l => l.Type == LogType.Warning && l.Message.Contains("Soft.psd", StringComparison.Ordinal));
                Assert.Single(warnings);
                Assert.Contains("could not be loaded", warnings[0].Message, StringComparison.Ordinal);
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
                ForwardLights.ResetSpotCookieForTests();
            }
        }
    }
}
