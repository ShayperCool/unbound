using System;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;

namespace UnityEngine
{
    /// <summary>
    /// Terrain.normalmapTexture as the Unity 6000.0.71f1 Editor makes it (Linux, OpenGL Core,
    /// NVIDIA: tests/projects/terrainnormalmap). An instanced terrain (drawInstanced) has it from
    /// the moment instancing is turned on, already filled; turning instancing off destroys it; a
    /// terrain drawn without instancing has none. It is a render texture named "TerrainNormalMap",
    /// one texel per heightmap sample, A2B10G10R10_UNormPack32 (not sRGB), with mip levels made
    /// from the first, bilinear, clamped, hidden and not saved (HideFlags 125). Each texel holds the
    /// heightmap's normal at that sample: the Sobel gradient of the heights (weights 1, 2, 1 across,
    /// edges clamped) in world units (the terrain's height over its cell size on each axis), the
    /// normal (-dx, 1, -dz) normalized and uploaded as floats n * 0.5 + 0.5 (R x, G up, B z, alpha
    /// one) into the 10-bit A2B10G10R10_UNormPack32 render texture (within the terrainnormalmap
    /// readback step, and matching instanced terrain grazing shading to 1/255 in scenecolor and
    /// terraininstanced). Height changes reach it at the next camera render (measured with one that
    /// did not show the terrain; Unbound refreshes it as cameras collect the terrain's draws, which
    /// they do whether it is on screen or not), not when they are made.
    /// The Editor draws it on its GPU: one value in about seven is one 8-bit step from this rule
    /// (the probe compares within that step). The other devices and releases are unmeasured.
    /// A map first read after its heights changed holds the heights from before (as of instancing
    /// turned on, or the last render), so it is made when instancing is turned on, and on enable
    /// for a terrain loaded with instancing on (unmeasured); an instanced terrain that had no
    /// TerrainData then, or was loaded inactive, makes it at the first read or render (unmeasured).
    /// Reading it from a destroyed terrain throws.
    /// </summary>
    public sealed partial class Terrain
    {
        /// <summary>Maximum row band uploaded per staging blit when filling the terrain normalmap,
        /// capping transient CPU/GPU staging memory (~2 MB for 2049-wide terrains) while keeping
        /// full RGBAFloat-to-A2B10G10R10 GPU quantization precision.</summary>
        const int NormalmapUploadStripRows = 64;

        RenderTexture m_Normalmap;
        TerrainData m_NormalmapData;
        internal int m_NormalmapVersion;

        /// <summary>Optional test-only observer invoked per uploaded normalmap row band
        /// (terrain, yStart, rowCount, stripColors, stagingTexture). Null in normal execution
        /// so no CPU normalmap texels are retained.</summary>
        internal static Action<Terrain, int, int, Color[], Texture2D> s_OnFillNormalmapStripForTests;

        /// <summary>An enabled terrain loaded with instancing on has its map from then on.</summary>
        void EnableNormalmap()
        {
            if (m_DrawInstanced && m_Normalmap == null) MakeNormalmap();
        }

        /// <summary>The normal map, when made (tests).</summary>
        internal RenderTexture NormalmapIfMade => m_Normalmap;

        /// <summary>The normal map of an instanced terrain (null otherwise; see the class).</summary>
        public RenderTexture normalmapTexture
        {
            get
            {
                ThrowIfDestroyed();
                if (!m_DrawInstanced) return null;
                if (m_Normalmap == null) MakeNormalmap();
                return m_Normalmap;
            }
        }

        void SetDrawInstanced(bool value)
        {
            if (m_DrawInstanced == value) return;
            m_DrawInstanced = value;
            if (value) MakeNormalmap();
            else ReleaseNormalmap();
        }

        /// <summary>Before the terrain is rendered: the heights changed since the normal map was
        /// made reach it.</summary>
        internal void UpdateNormalmap()
        {
            if (!m_DrawInstanced || m_TerrainData == null) return;
            if (m_Normalmap == null || !ReferenceEquals(m_NormalmapData, m_TerrainData)
                || m_Normalmap.width != m_TerrainData.heightmapResolution)
                MakeNormalmap();
            else if (m_NormalmapVersion != m_TerrainData.m_HeightsVersion)
                FillNormalmap();
        }

        void MakeNormalmap()
        {
            var data = m_TerrainData;
            if (data == null) return;
            int resolution = data.heightmapResolution;
            if (m_Normalmap == null || m_Normalmap.width != resolution)
            {
                ReleaseNormalmap();
                m_Normalmap = new RenderTexture(resolution, resolution, 0, GraphicsFormat.A2B10G10R10_UNormPack32)
                {
                    name = "TerrainNormalMap",
                    useMipMap = true,
                    autoGenerateMips = false,
                    filterMode = FilterMode.Bilinear,
                    wrapMode = TextureWrapMode.Clamp,
                    anisoLevel = 1,
                    hideFlags = (HideFlags)125,
                };
                m_Normalmap.Create();
            }
            m_NormalmapData = data;
            FillNormalmap();
        }

        static Texture2D CreateNormalmapStripTexture(int width, int height) =>
            new Texture2D(width, height, TextureFormat.RGBAFloat, false, true)
            {
                filterMode = FilterMode.Point,
                wrapMode = TextureWrapMode.Clamp,
                hideFlags = HideFlags.HideAndDontSave,
            };

        void FillNormalmap()
        {
            var data = m_TerrainData;
            int resolution = m_Normalmap.width;
            int stripRows = Math.Min(resolution, NormalmapUploadStripRows);
            // Blit makes its destination the active render texture: the script's stays active.
            var active = RenderTexture.SaveActive();
            Texture2D strip = null;
            try
            {
                var stripColors = new Color[resolution * stripRows];
                // Full-precision floats quantized to 10-bit UNORM by the blit into A2B10G10R10_UNormPack32.
                // Staging texture and color buffer are transient and destroyed immediately after blit
                // so neither CPU Color[] arrays nor GPU RGBAFloat staging textures remain resident.
                strip = CreateNormalmapStripTexture(resolution, stripRows);
                if (stripRows == resolution)
                {
                    NormalmapColorsRange(data, resolution, 0, resolution, stripColors, null);
                    strip.SetPixelData(stripColors, 0);
                    strip.ApplyQuietly(false);
                    Graphics.Blit(strip, m_Normalmap);
                    s_OnFillNormalmapStripForTests?.Invoke(this, 0, resolution, stripColors, strip);
                }
                else
                {
                    for (int y = 0; y < resolution; y += stripRows)
                    {
                        int rows = Math.Min(stripRows, resolution - y);
                        if (rows == stripRows)
                        {
                            NormalmapColorsRange(data, resolution, y, rows, stripColors, null);
                            strip.SetPixelData(stripColors, 0);
                            strip.ApplyQuietly(false);
                            Immediate.BlitInto(strip, m_Normalmap, new Rect(0, y, resolution, rows));
                            s_OnFillNormalmapStripForTests?.Invoke(this, y, rows, stripColors, strip);
                        }
                        else
                        {
                            var remColors = new Color[resolution * rows];
                            var rem = CreateNormalmapStripTexture(resolution, rows);
                            try
                            {
                                NormalmapColorsRange(data, resolution, y, rows, remColors, null);
                                rem.SetPixelData(remColors, 0);
                                rem.ApplyQuietly(false);
                                Immediate.BlitInto(rem, m_Normalmap, new Rect(0, y, resolution, rows));
                                s_OnFillNormalmapStripForTests?.Invoke(this, y, rows, remColors, rem);
                            }
                            finally
                            {
                                Object.DestroyImmediate(rem);
                            }
                        }
                    }
                }
            }
            finally
            {
                if (strip != null) Object.DestroyImmediate(strip);
                RenderTexture.RestoreActiveAndBind(active);
                if (ReferenceEquals(active.RenderTexture, m_Normalmap))
                    GfxStream.Viewport(new Rect(0, 0, resolution, resolution));
            }
            m_Normalmap.GenerateMips();
            m_NormalmapVersion = data.m_HeightsVersion;
        }

        void ReleaseNormalmap()
        {
            if (m_Normalmap != null) Object.DestroyImmediate(m_Normalmap);
            m_Normalmap = null;
            m_NormalmapData = null;
        }

        /// <summary>The normal map's texels in 8 bits (RGBA) for the heights of
        /// <paramref name="data"/> (see the class).</summary>
        internal static Color32[] NormalmapTexels(TerrainData data, int resolution)
        {
            var texels = new Color32[resolution * resolution];
            NormalmapColorsRange(data, resolution, 0, resolution, null, texels);
            return texels;
        }

        static void NormalmapColorsRange(TerrainData data, int resolution, int yStart, int rowCount, Color[] colors, Color32[] texels)
        {
            var size = data.size;
            float cells = Mathf.Max(1, resolution - 1);
            float cellX = size.x / cells, cellZ = size.z / cells;
            float heightUnit = size.y / TerrainData.MaxHeight;
            int yEnd = yStart + rowCount;
            int maxIdx = resolution - 1;
            var rawHeights = data.heightmapResolution == resolution ? data.RawHeights : null;
            if (rawHeights != null && rawHeights.Length >= resolution * resolution)
            {
                for (int y = yStart; y < yEnd; y++)
                {
                    int r0 = (y > 0 ? y - 1 : 0) * resolution;
                    int r1 = y * resolution;
                    int r2 = (y < maxIdx ? y + 1 : maxIdx) * resolution;
                    int outRow = (y - yStart) * resolution;
                    for (int x = 0; x < resolution; x++)
                    {
                        int x0 = x > 0 ? x - 1 : 0;
                        int x2 = x < maxIdx ? x + 1 : maxIdx;
                        var n = TerrainData.SobelNormal(
                            rawHeights[r0 + x0] * heightUnit, rawHeights[r1 + x0] * heightUnit, rawHeights[r2 + x0] * heightUnit,
                            rawHeights[r0 + x] * heightUnit, rawHeights[r2 + x] * heightUnit,
                            rawHeights[r0 + x2] * heightUnit, rawHeights[r1 + x2] * heightUnit, rawHeights[r2 + x2] * heightUnit,
                            cellX, cellZ);
                        int idx = outRow + x;
                        if (colors != null)
                            colors[idx] = new Color(Mathf.Clamp01(n.x * 0.5f + 0.5f), Mathf.Clamp01(n.y * 0.5f + 0.5f), Mathf.Clamp01(n.z * 0.5f + 0.5f), 1f);
                        if (texels != null)
                            texels[idx] = new Color32(Channel(n.x), Channel(n.y), Channel(n.z), 255);
                    }
                }
                return;
            }
            float H(int x, int y) => data.RawHeight(x, y) * heightUnit;
            for (int y = yStart; y < yEnd; y++)
            {
                int outRow = (y - yStart) * resolution;
                for (int x = 0; x < resolution; x++)
                {
                    var n = TerrainData.SobelNormal(
                        H(x - 1, y - 1), H(x - 1, y), H(x - 1, y + 1),
                        H(x, y - 1), H(x, y + 1),
                        H(x + 1, y - 1), H(x + 1, y), H(x + 1, y + 1),
                        cellX, cellZ);
                    int idx = outRow + x;
                    if (colors != null)
                        colors[idx] = new Color(Mathf.Clamp01(n.x * 0.5f + 0.5f), Mathf.Clamp01(n.y * 0.5f + 0.5f), Mathf.Clamp01(n.z * 0.5f + 0.5f), 1f);
                    if (texels != null)
                        texels[idx] = new Color32(Channel(n.x), Channel(n.y), Channel(n.z), 255);
                }
            }
        }

        /// <summary>A normal component as the Editor stores it: 8 bits of n * 0.5 + 0.5.</summary>
        static byte Channel(float component) => (byte)(Mathf.Clamp01(component * 0.5f + 0.5f) * 255 + 0.5f);
    }
}
