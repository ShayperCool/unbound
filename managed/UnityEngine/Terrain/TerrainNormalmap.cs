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
        RenderTexture m_Normalmap;
        Texture2D m_NormalmapSource;
        Color[] m_NormalmapColors;
        TerrainData m_NormalmapData;
        internal int m_NormalmapVersion;
        /// <summary>An enabled terrain loaded with instancing on has its map from then on.</summary>
        void EnableNormalmap()
        {
            if (m_DrawInstanced && m_Normalmap == null) MakeNormalmap();
        }

        /// <summary>The normal map and its texels, when made (tests).</summary>
        internal RenderTexture NormalmapIfMade => m_Normalmap;
        internal Color32[] NormalmapTexelsIfMade
        {
            get
            {
                if (m_NormalmapColors == null) return null;
                var texels = new Color32[m_NormalmapColors.Length];
                for (int i = 0; i < texels.Length; i++)
                {
                    var c = m_NormalmapColors[i];
                    texels[i] = new Color32((byte)(c.r * 255 + 0.5f), (byte)(c.g * 255 + 0.5f), (byte)(c.b * 255 + 0.5f), 255);
                }
                return texels;
            }
        }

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
                // Full-precision floats quantized to 10-bit UNORM by the blit into A2B10G10R10_UNormPack32.
                m_NormalmapSource = new Texture2D(resolution, resolution, TextureFormat.RGBAFloat, false, true)
                {
                    filterMode = FilterMode.Point,
                    wrapMode = TextureWrapMode.Clamp,
                    hideFlags = HideFlags.HideAndDontSave,
                };
            }
            m_NormalmapData = data;
            FillNormalmap();
        }

        void FillNormalmap()
        {
            var data = m_TerrainData;
            int resolution = m_Normalmap.width;
            if (m_NormalmapColors == null || m_NormalmapColors.Length != resolution * resolution)
                m_NormalmapColors = new Color[resolution * resolution];
            NormalmapColors(data, resolution, m_NormalmapColors, null);
            m_NormalmapSource.SetPixelData(m_NormalmapColors, 0);
            m_NormalmapSource.Apply(false);
            // Blit makes its destination the active render texture: the script's stays active.
            var active = RenderTexture.SaveActive();
            Graphics.Blit(m_NormalmapSource, m_Normalmap);
            RenderTexture.RestoreActiveAndBind(active);
            m_Normalmap.GenerateMips();
            m_NormalmapVersion = data.m_HeightsVersion;
        }

        void ReleaseNormalmap()
        {
            if (m_Normalmap != null) Object.DestroyImmediate(m_Normalmap);
            if (m_NormalmapSource != null) Object.DestroyImmediate(m_NormalmapSource);
            m_Normalmap = null;
            m_NormalmapSource = null;
            m_NormalmapColors = null;
            m_NormalmapData = null;
        }

        /// <summary>The normal map's texels in 8 bits (RGBA) for the heights of
        /// <paramref name="data"/> (see the class).</summary>
        internal static Color32[] NormalmapTexels(TerrainData data, int resolution)
        {
            var texels = new Color32[resolution * resolution];
            NormalmapColors(data, resolution, null, texels);
            return texels;
        }

        static void NormalmapColors(TerrainData data, int resolution, Color[] colors, Color32[] texels)
        {
            var size = data.size;
            float cells = Mathf.Max(1, resolution - 1);
            float cellX = size.x / cells, cellZ = size.z / cells;
            float heightUnit = size.y / TerrainData.MaxHeight;
            float H(int x, int y) => data.RawHeight(x, y) * heightUnit;
            for (int y = 0; y < resolution; y++)
            {
                for (int x = 0; x < resolution; x++)
                {
                    var n = TerrainData.SobelNormal(
                        H(x - 1, y - 1), H(x - 1, y), H(x - 1, y + 1),
                        H(x, y - 1), H(x, y + 1),
                        H(x + 1, y - 1), H(x + 1, y), H(x + 1, y + 1),
                        cellX, cellZ);
                    int idx = y * resolution + x;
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
