using System;
using UnityEngine.Experimental.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>TerrainData.heightmapTexture and TerrainData.holesTexture as measured on Unity
    /// 6000.0.71f1 (tests/projects/terraintextures).</summary>
    public class TerrainTexturesTests
    {
        [Fact]
        public void DefaultTexturesMatchMeasuredDescriptorsAndPreserveActiveTarget()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var td = new TerrainData();
            var target = new RenderTexture(4, 4, 0);
            var previous = RenderTexture.active;
            try
            {
                RenderTexture.active = target;

                var hm = td.heightmapTexture;
                Assert.NotNull(hm);
                Assert.Same(hm, td.heightmapTexture);
                Assert.Equal("TerrainHeightMap", hm.name);
                Assert.Equal((33, 33), (hm.width, hm.height));
                Assert.Equal(GraphicsFormat.R16_UNorm, hm.graphicsFormat);
                Assert.Equal(RenderTextureFormat.R16, hm.format);
                Assert.Equal(GraphicsFormat.None, hm.depthStencilFormat);
                Assert.Equal(0, hm.depth);
                Assert.Equal(1, hm.antiAliasing);
                Assert.False(hm.sRGB);
                Assert.False(hm.useMipMap);
                Assert.True(hm.autoGenerateMips);
                Assert.Equal(1, hm.mipmapCount);
                Assert.Equal(FilterMode.Bilinear, hm.filterMode);
                Assert.Equal(TextureWrapMode.Clamp, hm.wrapMode);
                Assert.Equal(1, hm.anisoLevel);
                Assert.Equal(0f, hm.mipMapBias);
                Assert.False(hm.enableRandomWrite);
                Assert.True(hm.IsCreated());
                Assert.Equal((HideFlags)125, hm.hideFlags);

                var holes = Assert.IsType<RenderTexture>(td.holesTexture);
                Assert.Same(holes, td.holesTexture);
                Assert.Equal("TerrainHolesMap", holes.name);
                Assert.Equal((32, 32), (holes.width, holes.height));
                Assert.Equal(GraphicsFormat.R8_UNorm, holes.graphicsFormat);
                Assert.Equal(RenderTextureFormat.R8, holes.format);
                Assert.Equal(GraphicsFormat.None, holes.depthStencilFormat);
                Assert.Equal(0, holes.depth);
                Assert.Equal(1, holes.antiAliasing);
                Assert.False(holes.sRGB);
                Assert.False(holes.useMipMap);
                Assert.True(holes.autoGenerateMips);
                Assert.Equal(1, holes.mipmapCount);
                Assert.Equal(FilterMode.Point, holes.filterMode);
                Assert.Equal(TextureWrapMode.Clamp, holes.wrapMode);
                Assert.Equal(1, holes.anisoLevel);
                Assert.Equal(0f, holes.mipMapBias);
                Assert.False(holes.enableRandomWrite);
                Assert.True(holes.IsCreated());
                Assert.Equal((HideFlags)125, holes.hideFlags);

                Assert.Same(target, RenderTexture.active);
            }
            finally
            {
                RenderTexture.active = previous;
                Object.DestroyImmediate(target);
                Object.DestroyImmediate(td);
            }
        }

        [Fact]
        public void MutationsRecreateTexturesWhileSyncAndCompressionTogglePreserveThem()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var td = new TerrainData();
            RenderTexture hmLast = null;
            Texture holesLast = null;
            try
            {
                var hm0 = td.heightmapTexture;
                var holes0 = td.holesTexture;

                td.SetHeights(0, 0, new float[,] { { 0.5f } });
                var hm1 = td.heightmapTexture;
                Assert.NotSame(hm0, hm1);
                Assert.True(hm0 == null);

                td.SetHeightsDelayLOD(3, 3, new float[,] { { 0.75f } });
                var hm2 = td.heightmapTexture;
                Assert.NotSame(hm1, hm2);
                Assert.True(hm1 == null);

                td.SyncHeightmap();
                Assert.Same(hm2, td.heightmapTexture);

                td.SetHoles(0, 0, new bool[,] { { false } });
                var holes1 = td.holesTexture;
                Assert.NotSame(holes0, holes1);
                Assert.True(holes0 == null);

                td.SetHolesDelayLOD(4, 4, new bool[,] { { false } });
                var holes2 = td.holesTexture;
                Assert.NotSame(holes1, holes2);
                Assert.True(holes1 == null);

                td.SyncTexture(TerrainData.HolesTextureName);
                Assert.Same(holes2, td.holesTexture);

                td.enableHolesTextureCompression = false;
                Assert.Same(holes2, td.holesTexture);
                Assert.False(holes2 == null);

                td.heightmapResolution = 65;
                var hm65 = td.heightmapTexture;
                var holes64 = td.holesTexture;
                Assert.NotSame(hm2, hm65);
                Assert.True(hm2 == null);
                Assert.Equal((65, 65), (hm65.width, hm65.height));
                Assert.NotSame(holes2, holes64);
                Assert.True(holes2 == null);
                Assert.Equal((64, 64), (holes64.width, holes64.height));

                hmLast = hm65;
                holesLast = holes64;
            }
            finally
            {
                Object.DestroyImmediate(td);
            }

            Assert.True(hmLast == null);
            Assert.True(holesLast == null);
            Assert.Throws<MissingReferenceException>(() => _ = td.heightmapTexture);
            Assert.Throws<MissingReferenceException>(() => _ = td.holesTexture);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsUnsupportedNullFallback()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var td = new TerrainData();
            try
            {
                Assert.Null(td.heightmapTexture);
                Assert.Null(td.holesTexture);
            }
            finally
            {
                Object.DestroyImmediate(td);
            }
            Assert.Throws<MissingReferenceException>(() => _ = td.heightmapTexture);
            Assert.Throws<MissingReferenceException>(() => _ = td.holesTexture);
        }
    }
}
