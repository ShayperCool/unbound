using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Terrain.normalmapTexture as the Unity 6000.0.71f1 Editor makes it
    /// (tests/projects/terrainnormalmap): an instanced terrain's normal map of its heights.</summary>
    [Collection("Frames")]
    public class TerrainNormalmapTests
    {
        static (GameObject, Terrain, TerrainData) Make(float[,] heights)
        {
            var data = new TerrainData { heightmapResolution = 33 };
            data.size = new Vector3(64, 16, 64);
            if (heights != null) data.SetHeights(0, 0, heights);
            var go = new GameObject("terrain normal map");
            var terrain = go.AddComponent<Terrain>();
            terrain.terrainData = data;
            return (go, terrain, data);
        }

        [Fact]
        public void AnInstancedTerrainHasItFromTheStartAndLosesItWithInstancing()
        {
            var (go, terrain, data) = Make(null);
            try
            {
                Assert.Null(terrain.normalmapTexture);
                terrain.drawInstanced = true;
                var map = terrain.normalmapTexture;
                Assert.NotNull(map);
                Assert.Same(map, terrain.normalmapTexture);
                Assert.Equal("TerrainNormalMap", map.name);
                Assert.Equal((33, 33), (map.width, map.height));
                Assert.Equal(GraphicsFormat.A2B10G10R10_UNormPack32, map.graphicsFormat);
                Assert.Equal(RenderTextureFormat.ARGB2101010, map.format);
                Assert.True(map.useMipMap);
                Assert.False(map.autoGenerateMips);
                Assert.Equal(6, map.mipmapCount);
                Assert.Equal(FilterMode.Bilinear, map.filterMode);
                Assert.Equal(TextureWrapMode.Clamp, map.wrapMode);
                Assert.False(map.sRGB);
                Assert.Equal((HideFlags)125, map.hideFlags);
                Assert.True(map.IsCreated());
                terrain.drawInstanced = false;
                Assert.True(map == null);
                Assert.Null(terrain.normalmapTexture);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(data);
            }
        }

        [Fact]
        public void TheFormatsAreTenBitsWithoutATextureFormat()
        {
            Assert.Equal(GraphicsFormat.A2B10G10R10_UNormPack32, Terrain.normalmapFormat);
            Assert.Equal(RenderTextureFormat.ARGB2101010, Terrain.normalmapRenderTextureFormat);
            Assert.Equal((TextureFormat)0, Terrain.normalmapTextureFormat);
        }

        /// <summary>A sawtooth along x (1/16 of the 16-unit height per 2-unit cell: a slope of
        /// 1/2) with one flat row: at the clamped left edge the slope halves; beside the flat row
        /// the Sobel weights (1, 2, 1 across) give 3/8 along x and a slope across. Central
        /// differences or cells of size / resolution would give other bytes.</summary>
        [Fact]
        public void TexelsAreTheSobelNormalsInEightBits()
        {
            var heights = new float[33, 33];
            for (int y = 0; y < 33; y++)
                for (int x = 0; x < 33; x++)
                    heights[y, x] = y == 20 ? 0 : (x % 16) / 16f;
            var (go, _, data) = Make(heights);
            try
            {
                var texels = Terrain.NormalmapTexels(data, 33);
                // normalize(-0.25, 1, 0).
                Assert.Equal(new Color32(97, 251, 128, 255), texels[16 * 33]);
                // normalize(-0.375, 1, 2): the flat row above makes both slopes.
                Assert.Equal(new Color32(106, 184, 240, 255), texels[19 * 33 + 8]);
                var flat = Terrain.NormalmapTexels(new TerrainData { heightmapResolution = 33 }, 33);
                Assert.All(flat, t => Assert.Equal(new Color32(128, 255, 128, 255), t));
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(data);
            }
        }

        /// <summary>Captures texels and staging textures uploaded during FillNormalmap for a
        /// specific terrain without Terrain retaining any CPU Color[] array in normal execution.</summary>
        sealed class NormalmapCapture : IDisposable
        {
            readonly Terrain m_Terrain;
            readonly Action<Terrain, int, int, Color[], Texture2D> m_Previous;
            public Color32[] Texels { get; private set; }
            public int StripCount { get; private set; }
            public int TotalRows { get; private set; }
            public List<Texture2D> StagingTextures { get; } = new List<Texture2D>();
            public List<Texture2D> AllStagingTextures { get; } = new List<Texture2D>();

            public NormalmapCapture(Terrain terrain)
            {
                m_Terrain = terrain;
                m_Previous = Terrain.s_OnFillNormalmapStripForTests;
                Terrain.s_OnFillNormalmapStripForTests = OnStrip;
            }

            void OnStrip(Terrain terrain, int yStart, int rowCount, Color[] stripColors, Texture2D stagingTexture)
            {
                m_Previous?.Invoke(terrain, yStart, rowCount, stripColors, stagingTexture);
                if (!ReferenceEquals(terrain, m_Terrain)) return;
                Assert.NotNull((object)stagingTexture);
                Assert.False(stagingTexture.m_Destroyed);
                int resolution = terrain.NormalmapIfMade.width;
                if (yStart == 0 || Texels == null || Texels.Length != resolution * resolution)
                {
                    Texels = new Color32[resolution * resolution];
                    StripCount = 0;
                    TotalRows = 0;
                    StagingTextures.Clear();
                }
                StripCount++;
                TotalRows += rowCount;
                StagingTextures.Add(stagingTexture);
                AllStagingTextures.Add(stagingTexture);
                int rowOffset = yStart * resolution;
                for (int i = 0; i < stripColors.Length; i++)
                {
                    var c = stripColors[i];
                    Texels[rowOffset + i] = new Color32((byte)(c.r * 255 + 0.5f), (byte)(c.g * 255 + 0.5f), (byte)(c.b * 255 + 0.5f), 255);
                }
            }

            public void Dispose() => Terrain.s_OnFillNormalmapStripForTests = m_Previous;
        }

        /// <summary>Height changes reach the normal map when the terrain is next rendered; making
        /// and refreshing it leave the script's active render texture active.</summary>
        [Fact]
        public void HeightChangesWaitForTheNextRender()
        {
            var (go, terrain, data) = Make(null);
            var target = new RenderTexture(4, 4, 0);
            var previous = RenderTexture.active;
            using var capture = new NormalmapCapture(terrain);
            try
            {
                RenderTexture.active = target;
                terrain.drawInstanced = true;
                var map = terrain.normalmapTexture;
                Assert.Same(target, RenderTexture.active);
                Assert.Single(capture.StagingTextures);
                AssertAllDestroyed(capture.StagingTextures);
                var before = (Color32[])capture.Texels.Clone();
                int made = data.m_HeightsVersion;
                data.SetHeights(10, 12, new float[,] { { 0.25f } });
                Assert.Same(map, terrain.normalmapTexture);
                Assert.Equal(made, terrain.m_NormalmapVersion);
                terrain.UpdateNormalmap();
                Assert.Same(map, terrain.normalmapTexture);
                Assert.Equal(data.m_HeightsVersion, terrain.m_NormalmapVersion);
                Assert.Same(target, RenderTexture.active);
                Assert.Single(capture.StagingTextures);
                AssertAllDestroyed(capture.AllStagingTextures);
                // Beside the raised sample (its own Sobel gradient is zero).
                Assert.NotEqual(before[12 * 33 + 11], capture.Texels[12 * 33 + 11]);
            }
            finally
            {
                RenderTexture.active = previous;
                Object.DestroyImmediate(target);
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(data);
            }
        }

        /// <summary>A map first read after the heights changed holds the heights from before (the
        /// Editor's, tests/projects/terrainnormalmap firstread.*): it is made with instancing.</summary>
        [Fact]
        public void AMapFirstReadAfterAHeightChangeHoldsTheHeightsFromBefore()
        {
            var (go, terrain, data) = Make(null);
            using var capture = new NormalmapCapture(terrain);
            try
            {
                terrain.drawInstanced = true;
                Assert.NotNull(terrain.NormalmapIfMade);
                data.SetHeights(10, 12, new float[,] { { 0.25f } });
                Assert.NotNull(terrain.normalmapTexture);
                Assert.Equal(new Color32(128, 255, 128, 255), capture.Texels[12 * 33 + 11]);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(data);
            }
        }

        /// <summary>Multi-strip upload covers every row including the partial tail strip, matches
        /// NormalmapTexels exactly, retains no Color[] or staging Texture2D on Terrain, and updates
        /// after SetHeights + UpdateNormalmap.</summary>
        [Fact]
        public void MultiStripNormalmapUploadRetainsNoCpuCopiesAndMatchesExactNormals()
        {
            const int res = 129; // > 64-row strip: exercises 2 full strips + 1-row remainder strip.
            var heights = new float[res, res];
            for (int y = 0; y < res; y++)
                for (int x = 0; x < res; x++)
                    heights[y, x] = ((x * 7 + y * 13) % 64) / 64f;
            var data = new TerrainData { heightmapResolution = res };
            data.size = new Vector3(128, 32, 128);
            data.SetHeights(0, 0, heights);
            var go = new GameObject("terrain normal map multi-strip");
            var terrain = go.AddComponent<Terrain>();
            terrain.terrainData = data;
            var target = new RenderTexture(4, 4, 0);
            var previous = RenderTexture.active;
            using var capture = new NormalmapCapture(terrain);
            try
            {
                RenderTexture.active = target;
                terrain.drawInstanced = true;
                var map = terrain.normalmapTexture;
                Assert.NotNull(map);
                Assert.False(map.m_Destroyed);
                Assert.Same(target, RenderTexture.active);
                Assert.Equal(3, capture.StripCount);
                Assert.Equal(res, capture.TotalRows);
                Assert.Equal(Terrain.NormalmapTexels(data, res), capture.Texels);
                Assert.Equal(3, capture.StagingTextures.Count);
                Assert.Same(capture.StagingTextures[0], capture.StagingTextures[1]);
                Assert.NotSame(capture.StagingTextures[0], capture.StagingTextures[2]);
                AssertAllDestroyed(capture.StagingTextures);

                var firstPassStrip = capture.StagingTextures[0];
                var firstPassRemainder = capture.StagingTextures[2];

                // Terrain must not retain any Color[] or Texture2D staging copy.
                foreach (var field in typeof(Terrain).GetFields(BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public))
                {
                    if (field.FieldType == typeof(Color[]) || field.FieldType == typeof(Texture2D))
                        Assert.Null(field.GetValue(terrain));
                }

                // Mutation across strip boundary + remainder row refreshes cleanly and destroys staging textures.
                var beforeRow64 = capture.Texels[64 * res + 11];
                var beforeRow128 = capture.Texels[128 * res + 11];
                data.SetHeights(10, 64, new float[,] { { 1.0f } });
                data.SetHeights(10, 128, new float[,] { { 1.0f } });
                terrain.UpdateNormalmap();
                Assert.Equal(3, capture.StripCount);
                Assert.Equal(res, capture.TotalRows);
                Assert.Equal(Terrain.NormalmapTexels(data, res), capture.Texels);
                Assert.NotEqual(beforeRow64, capture.Texels[64 * res + 11]);
                Assert.NotEqual(beforeRow128, capture.Texels[128 * res + 11]);
                Assert.Equal(3, capture.StagingTextures.Count);
                Assert.Same(capture.StagingTextures[0], capture.StagingTextures[1]);
                Assert.NotSame(capture.StagingTextures[0], capture.StagingTextures[2]);
                Assert.NotSame(firstPassStrip, capture.StagingTextures[0]);
                Assert.NotSame(firstPassRemainder, capture.StagingTextures[2]);
                AssertAllDestroyed(capture.AllStagingTextures);
            }
            finally
            {
                RenderTexture.active = previous;
                Object.DestroyImmediate(target);
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(data);
            }
        }

        static void AssertAllDestroyed(List<Texture2D> textures)
        {
            Assert.NotEmpty(textures);
            foreach (var texture in textures)
            {
                Assert.NotNull((object)texture);
                Assert.True(texture.m_Destroyed);
                Assert.True(texture == null);
                Assert.Null(ObjectRegistry.FindById(texture.m_InstanceID));
            }
        }

        /// <summary>Reading the map of a destroyed terrain throws, as for any member of a
        /// destroyed object; destroying the terrain releases its map.</summary>
        [Fact]
        public void ADestroyedTerrainsMapCannotBeRead()
        {
            var (go, terrain, data) = Make(null);
            try
            {
                terrain.drawInstanced = true;
                var map = terrain.normalmapTexture;
                Object.DestroyImmediate(go);
                Assert.True(map == null);
                Assert.Throws<MissingReferenceException>(() => terrain.normalmapTexture);
            }
            finally
            {
                if (go != null) Object.DestroyImmediate(go);
                Object.DestroyImmediate(data);
            }
        }
    }
}
