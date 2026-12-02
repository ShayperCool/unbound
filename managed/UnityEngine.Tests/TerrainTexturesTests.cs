using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>TerrainData.heightmapTexture and TerrainData.holesTexture as measured on Unity
    /// 6000.0.71f1 (tests/projects/terraintextures).</summary>
    public class TerrainTexturesTests
    {
        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception.ToString()));
        }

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

                Assert.False(td.IsHolesTextureCompressed());
                var holes = Assert.IsType<RenderTexture>(td.holesTexture);
                Assert.Same(holes, td.holesTexture);
                Assert.Same(holes, td.GetHolesTexture());
                Assert.Same(holes, td.holesRenderTexture);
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
        public void SetHeightsRoundsHalfwayValuesUpOnMeasuredRelease()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var td = new TerrainData();
            try
            {
                td.SetHeights(0, 0, new float[,]
                {
                    { 0.25f, 0.5f, 0.75f, 1.0f },
                    { 0.5f / 32766f, float.NaN, -1f, 2f },
                });
                Assert.Equal(8192, td.RawHeight(0, 0));
                Assert.Equal(16383, td.RawHeight(1, 0));
                Assert.Equal(24575, td.RawHeight(2, 0));
                Assert.Equal(32766, td.RawHeight(3, 0));
                Assert.Equal(1, td.RawHeight(0, 1));
                Assert.Equal(0, td.RawHeight(1, 1));
                Assert.Equal(0, td.RawHeight(2, 1));
                Assert.Equal(32766, td.RawHeight(3, 1));
            }
            finally
            {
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
                Assert.True(td.HasHeightmapStaging);
                Assert.True(td.HasHolesStaging);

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
                Assert.False(td.HasHeightmapStaging);
                Assert.False(td.HasHolesStaging);
                var hm65 = td.heightmapTexture;
                var holes64 = td.holesTexture;
                Assert.NotSame(hm2, hm65);
                Assert.True(hm2 == null);
                Assert.Equal((65, 65), (hm65.width, hm65.height));
                Assert.NotSame(holes2, holes64);
                Assert.True(holes2 == null);
                Assert.Equal((64, 64), (holes64.width, holes64.height));

                td.heightmapResolution = 33;
                Assert.False(td.HasHeightmapStaging);
                Assert.False(td.HasHolesStaging);

                hmLast = td.heightmapTexture;
                holesLast = td.holesTexture;
            }
            finally
            {
                Object.DestroyImmediate(td);
            }

            Assert.True(hmLast == null);
            Assert.True(holesLast == null);
            Assert.Throws<MissingReferenceException>(() => _ = td.heightmapTexture);
            Assert.Throws<MissingReferenceException>(() => _ = td.holesTexture);
            Assert.Throws<MissingReferenceException>(() => _ = td.GetHolesTexture());
            Assert.Throws<MissingReferenceException>(() => _ = td.holesRenderTexture);
        }

        [Fact]
        public void ReadSerializedInvalidatesExistingTexturesAndReleasesStaging()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var td = new TerrainData();
            try
            {
                var hmBefore = td.heightmapTexture;
                var holesBefore = td.holesTexture;
                Assert.Equal((33, 33), (hmBefore.width, hmBefore.height));
                Assert.Equal((32, 32), (holesBefore.width, holesBefore.height));
                Assert.True(td.HasHeightmapStaging);
                Assert.True(td.HasHolesStaging);

                var doc = new YNode
                {
                    Kind = YKind.Map,
                    Keys = new[] { "m_Heightmap" },
                    Values = new[]
                    {
                        new YNode
                        {
                            Kind = YKind.Map,
                            Keys = new[] { "m_Resolution", "m_EnableHolesTextureCompression" },
                            Values = new[]
                            {
                                new YNode { Kind = YKind.Scalar, Scalar = "65" },
                                new YNode { Kind = YKind.Scalar, Scalar = "1" },
                            },
                        },
                    },
                };
                td.ReadSerialized(doc, null);

                Assert.True(hmBefore == null);
                Assert.True(holesBefore == null);
                Assert.False(td.HasHeightmapStaging);
                Assert.False(td.HasHolesStaging);

                var hmAfter = td.heightmapTexture;
                var holesAfter = td.holesTexture;
                Assert.NotSame(hmBefore, hmAfter);
                Assert.NotSame(holesBefore, holesAfter);
                Assert.Equal((65, 65), (hmAfter.width, hmAfter.height));
                Assert.Equal((64, 64), (holesAfter.width, holesAfter.height));
            }
            finally
            {
                Object.DestroyImmediate(td);
            }
        }

        [Fact]
        public void DirtyRegionWarnsOnlyWhenGpuTextureIsMaterialized()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            var td = new TerrainData();
            try
            {
                TerrainData.ResetReportedUnsupported();
                Debug.unityLogger.logHandler = capture;

                td.DirtyHeightmapRegion(new RectInt(0, 0, 2, 2), TerrainHeightmapSyncControl.HeightAndLod);
                td.DirtyTextureRegion(TerrainData.HolesTextureName, new RectInt(0, 0, 2, 2), false);
                Assert.DoesNotContain(capture.Entries, e => e.Message.Contains("DirtyHeightmapRegion"));
                Assert.DoesNotContain(capture.Entries, e => e.Message.Contains("DirtyTextureRegion"));

                _ = td.heightmapTexture;
                _ = td.holesTexture;
                td.DirtyHeightmapRegion(new RectInt(0, 0, 2, 2), TerrainHeightmapSyncControl.HeightAndLod);
                td.DirtyTextureRegion(TerrainData.HolesTextureName, new RectInt(0, 0, 2, 2), false);

                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("DirtyHeightmapRegion"));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("DirtyTextureRegion"));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Object.DestroyImmediate(td);
            }
        }

        [Fact]
        public void UnmeasuredReleaseRetainsUnsupportedNullFallbackAndLogsWarnings()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            var td = new TerrainData();
            try
            {
                TerrainData.ResetReportedUnsupported();
                Debug.unityLogger.logHandler = capture;

                Assert.True(td.IsHolesTextureCompressed());
                Assert.Null(td.heightmapTexture);
                Assert.Null(td.holesTexture);
                Assert.Null(td.GetHolesTexture());
                Assert.Null(td.holesRenderTexture);

                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("TerrainData.heightmapTexture"));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("TerrainData.holesTexture"));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("TerrainData.GetHolesTexture"));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Object.DestroyImmediate(td);
            }
            Assert.Throws<MissingReferenceException>(() => _ = td.heightmapTexture);
            Assert.Throws<MissingReferenceException>(() => _ = td.holesTexture);
            Assert.Throws<MissingReferenceException>(() => _ = td.GetHolesTexture());
            Assert.Throws<MissingReferenceException>(() => _ = td.holesRenderTexture);
        }
    }
}
