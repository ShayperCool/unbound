using System;
using UnityEngine.Experimental.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class WebCamTextureTests
    {
        static int StubHits(string member)
        {
            foreach (var entry in Unbound.Runtime.Stubs.HitReport())
                if (entry.Key == member)
                    return entry.Value;
            return 0;
        }

        [Fact]
        public void DefaultsLifecycleAndReadbacksMatchMeasured6000_0()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);

            var w = new WebCamTexture();
            try
            {
                Assert.Equal("no camera available.", w.deviceName);
                Assert.Equal((GraphicsFormat)88, w.graphicsFormat);
                Assert.True(w.isReadable);
                Assert.True(w.isDataSRGB);
                Assert.Equal(typeof(Texture), typeof(WebCamTexture).GetProperty(nameof(Texture.isReadable))!.DeclaringType);
                Assert.Equal(16, w.width);
                Assert.Equal(16, w.height);
                Assert.False(w.isPlaying);
                Assert.Null(w.autoFocusPoint);
                Assert.Equal(new Vector2(-1f, -1f), w.internalAutoFocusPoint);

                // deviceName setter transitions
                w.deviceName = "custom";
                Assert.Equal("custom", w.deviceName);
                w.deviceName = "";
                Assert.Equal("no camera available.", w.deviceName);
                w.deviceName = null;
                Assert.Equal("no camera available.", w.deviceName);
                w.deviceName = "again";
                Assert.Equal("again", w.deviceName);

                // Desktop Linux has no autofocus hardware support: setter keeps internalAutoFocusPoint (-1, -1).
                w.autoFocusPoint = new Vector2(0.5f, 0.25f);
                Assert.Null(w.autoFocusPoint);
                Assert.Equal(new Vector2(-1f, -1f), w.internalAutoFocusPoint);

                // Non-running pixel readbacks
                Assert.Equal(Color.black, w.GetPixel(0, 0));
                Assert.Equal(Color.black, w.GetPixel(-1, -1));
                Assert.Equal(Color.black, w.GetPixel(100, 100));

                w.name = "MyCam";
                var exPix = Assert.Throws<ArgumentException>(() => w.GetPixels());
                Assert.Equal("WebCamTexture.GetPixels: webcam is not running. (Texture 'MyCam')", exPix.Message);
                var exRect = Assert.Throws<ArgumentException>(() => w.GetPixels(0, 0, 2, 2));
                Assert.Equal("WebCamTexture.GetPixels: webcam is not running. (Texture 'MyCam')", exRect.Message);

                var exSmall = Assert.Throws<ArgumentException>(() => w.GetPixels32(new Color32[4]));
                Assert.Equal("WebCamTexture.GetPixels32: the size of data to be written is outside the target buffer bounds. (Texture 'MyCam')", exSmall.Message);
                var ex32 = Assert.Throws<ArgumentException>(() => w.GetPixels32(new Color32[256]));
                Assert.Equal("WebCamTexture.GetPixels32: webcam is not running. (Texture 'MyCam')", ex32.Message);
                var ex32Null = Assert.Throws<ArgumentException>(() => w.GetPixels32(null));
                Assert.Equal("WebCamTexture.GetPixels32: webcam is not running. (Texture 'MyCam')", ex32Null.Message);
            }
            finally
            {
                Object.DestroyImmediate(w);
            }

            Assert.Throws<MissingReferenceException>(() => _ = w.deviceName);
            Assert.Throws<MissingReferenceException>(() => _ = w.graphicsFormat);
            Assert.Throws<MissingReferenceException>(() => _ = w.isReadable);
            Assert.Throws<MissingReferenceException>(() => _ = w.GetPixel(0, 0));
            Assert.Throws<MissingReferenceException>(() => _ = w.GetPixels());
            Assert.Throws<MissingReferenceException>(() => _ = w.GetPixels32());

            var named = new WebCamTexture("cam", 320, 240, 15);
            try
            {
                Assert.Equal("cam", named.deviceName);
                Assert.Equal(320, named.requestedWidth);
                Assert.Equal(240, named.requestedHeight);
                Assert.Equal(15f, named.requestedFPS);
                Assert.Equal((GraphicsFormat)88, named.graphicsFormat);
                Assert.True(named.isReadable);
            }
            finally
            {
                Object.DestroyImmediate(named);
            }
        }

        [Fact]
        public void UnmeasuredFamilyKeepsFallbackDefaultsAndReportsReadbackStubs()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);

            int gpBefore = StubHits("UnityEngine.WebCamTexture.GetPixel");
            int gpsBefore = StubHits("UnityEngine.WebCamTexture.GetPixels");
            int gp32Before = StubHits("UnityEngine.WebCamTexture.GetPixels32");
            int iafBefore = StubHits("UnityEngine.WebCamTexture.internalAutoFocusPoint");

            var w = new WebCamTexture();
            try
            {
                Assert.Equal("", w.deviceName);
                Assert.Equal(GraphicsFormat.R8G8B8A8_SRGB, w.graphicsFormat);
                Assert.False(w.isReadable);

                w.autoFocusPoint = new Vector2(0.5f, 0.25f);
                Assert.Equal(new Vector2(0.5f, 0.25f), w.autoFocusPoint);

                _ = w.internalAutoFocusPoint;
                w.internalAutoFocusPoint = Vector2.zero;
                Assert.Equal(default(Color), w.GetPixel(0, 0));
                Assert.Empty(w.GetPixels());
                Assert.Empty(w.GetPixels(0, 0, 2, 2));
                Assert.Empty(w.GetPixels32());
                Assert.Empty(w.GetPixels32(new Color32[4]));
            }
            finally
            {
                Object.DestroyImmediate(w);
            }

            Assert.True(StubHits("UnityEngine.WebCamTexture.GetPixel") > gpBefore);
            Assert.True(StubHits("UnityEngine.WebCamTexture.GetPixels") >= gpsBefore + 2);
            Assert.True(StubHits("UnityEngine.WebCamTexture.GetPixels32") >= gp32Before + 2);
            Assert.True(StubHits("UnityEngine.WebCamTexture.internalAutoFocusPoint") >= iafBefore + 2);
        }
    }
}
