using System;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;

namespace UnityEngine
{
    /// <summary>
    /// A texture whose tiles are made resident one by one (UpdateTile, UpdateTileRaw) and released
    /// (UnloadTile). Unbound keeps every tile of an ordinary texture of the same size, format and
    /// mips: a tile that is not loaded holds zeros, which is what the Editor samples there
    /// (Unity 6000.0.71f1 Editor on OpenGL Core and Vulkan, tests/projects/graphicsgaps sparse.*).
    /// A tile covers 64 KiB on OpenGL Core and Vulkan (256x256 texels of 1 byte, 256x128 of 2,
    /// 128x128 of 4, 128x64 of 8, 64x64 of 16 bytes) and 16 KiB on Metal 6000.0 (128x128 of 1,
    /// 128x64 of 2, 64x64 of 4, 64x32 of 8, 32x32 of 16 bytes; Unity 6000.0.71f1 macOS Metal
    /// Editor, tests/projects/metalsparse). The minimum texture size checked by Unity is 64 KiB
    /// across all devices. Block-compressed formats are not supported (unmeasured): creating one
    /// fails with an error.
    /// </summary>
    public sealed partial class SparseTexture : Texture
    {
        /// <summary>The bytes a tile covers.</summary>
        const int TileBytes = 65536;

        Texture2D m_Tiles;
        /// <summary>The texels are 8-bit RGBA: the tiles are the texture's pixels.</summary>
        bool m_Rgba8;
        /// <summary>The backing Texture2D supports GetPixelData for raw byte writes.</summary>
        bool m_UsesPixelData;

        GraphicsFormat m_GraphicsFormat;
        int m_TileWidth, m_TileHeight;

        public int tileWidth => m_TileWidth;
        public int tileHeight => m_TileHeight;
        public bool isCreated => m_Tiles != null;
        public override GraphicsFormat graphicsFormat => m_GraphicsFormat;
        internal override GraphicsFormat GraphicsFormatOf() => m_GraphicsFormat;
        internal override int MipmapCount() => m_Tiles != null ? m_Tiles.mipmapCount : 1;

        public SparseTexture(int width, int height, DefaultFormat format, int mipCount)
            : this(width, height, SystemInfo.GetGraphicsFormat(format), mipCount)
        {
        }

        public SparseTexture(int width, int height, GraphicsFormat format, int mipCount)
        {
            if (ValidateFormat(format, width, height) && ValidateSize(width, height, format))
                Create(width, height, format, mipCount);
            else
                MarkDestroyed();
        }

        public SparseTexture(int width, int height, TextureFormat textureFormat, int mipCount)
            : this(width, height, textureFormat, mipCount, false)
        {
        }

        public SparseTexture(int width, int height, TextureFormat textureFormat, int mipCount, [Internal.DefaultValue("false")] bool linear)
        {
            if (GraphicsFormatUtility.IsCrunchFormat(textureFormat)) throw new ArgumentException("Crunched SparseTexture is not supported.");
            if (!ValidateFormat(textureFormat, width, height))
            {
                MarkDestroyed();
                return;
            }
            // sRGB only in a linear-space project, as Texture2D's (a gamma project's RGBA32 is
            // R8G8B8A8_UNorm: tests/projects/graphicsgaps sparse.graphicsFormat).
            var format = GraphicsFormatUtility.GetGraphicsFormat(textureFormat, !linear && QualitySettings.activeColorSpace == ColorSpace.Linear);
            if (!SystemInfo.IsFormatSupported(format, GraphicsFormatUsage.Sparse))
            {
                Debug.LogError($"Creation of a SparseTexture with '{textureFormat}' is not supported on this platform.");
                MarkDestroyed();
            }
            else if (ValidateSize(width, height, format))
                Create(width, height, format, mipCount);
            else
                MarkDestroyed();
        }

        internal bool ValidateFormat(TextureFormat format, int width, int height)
        {
            if (GraphicsFormatUtility.IsCompressedFormat(format))
            {
                Debug.LogError($"Unbound: a SparseTexture of the block-compressed format {format} is not supported (unmeasured).");
                return false;
            }
            return true;
        }

        internal bool ValidateFormat(GraphicsFormat format, int width, int height)
        {
            if (!SystemInfo.IsFormatSupported(format, GraphicsFormatUsage.Sparse))
            {
                Debug.LogError($"Texture creation failed. '{format}' is not supported for Sparse usage on this platform. Use 'SystemInfo.IsFormatSupported' C# API to check format support.");
                return false;
            }
            if (GraphicsFormatUtility.IsCompressedFormat(format))
            {
                Debug.LogError($"Unbound: a SparseTexture of the block-compressed format {format} is not supported (unmeasured).");
                return false;
            }
            return true;
        }

        internal bool ValidateSize(int width, int height, GraphicsFormat format)
        {
            long bytes = (long)GraphicsFormatUtility.GetBlockSize(format) * (width / GraphicsFormatUtility.GetBlockWidth(format)) * (height / GraphicsFormatUtility.GetBlockHeight(format));
            if (bytes < TileBytes)
            {
                Debug.LogError("SparseTexture creation failed. The minimum size in bytes of a SparseTexture is 64KB.", this);
                return false;
            }
            return true;
        }

        void Create(int width, int height, GraphicsFormat format, int mipCount)
        {
            var textureFormat = GraphicsFormatUtility.GetTextureFormat(format);
            int texel = (int)GraphicsFormatUtility.GetBlockSize(format);
            bool tiles16KiB = Compat.MetalSparseAndLockMeasured && GraphicsDeviceProfile.Current.SparseTiles16KiB;
            (m_TileWidth, m_TileHeight) = tiles16KiB
                ? texel switch
                {
                    1 => (128, 128),
                    2 => (128, 64),
                    4 => (64, 64),
                    8 => (64, 32),
                    16 => (32, 32),
                    _ => (0, 0),
                }
                : texel switch
                {
                    1 => (256, 256),
                    2 => (256, 128),
                    4 => (128, 128),
                    8 => (128, 64),
                    16 => (64, 64),
                    _ => (0, 0),
                };
            if (m_TileWidth == 0 || (int)textureFormat <= 0)
            {
                Debug.LogError($"Unbound: a SparseTexture of the format {format} is not supported (unmeasured).");
                MarkDestroyed();
                return;
            }
            m_GraphicsFormat = format;
            m_Width = width;
            m_Height = height;
            m_Tiles = new Texture2D(width, height, format, mipCount, mipCount != 1 ? TextureCreationFlags.MipChain : TextureCreationFlags.None)
            {
                name = "SparseTexture tiles",
                hideFlags = HideFlags.HideAndDontSave,
                filterMode = filterMode,
                wrapModeU = wrapModeU,
                wrapModeV = wrapModeV,
                anisoLevel = anisoLevel,
            };
            // Every tile starts unloaded: zero. A texture of 8-bit RGBA texels keeps them as its
            // pixels, which an update sends as they are (no copy of the texture per update).
            m_Rgba8 = format == GraphicsFormat.R8G8B8A8_UNorm || format == GraphicsFormat.R8G8B8A8_SRGB;
            m_UsesPixelData = !m_Rgba8 && Texture2DTexels.Coded(textureFormat);
            if (m_Rgba8)
            {
                for (int mip = 0; mip < m_Tiles.mipmapCount; mip++)
                    m_Tiles.SetPixels32(new Color32[Math.Max(1, width >> mip) * Math.Max(1, height >> mip)], mip);
            }
            else if (m_UsesPixelData)
            {
                for (int mip = 0; mip < m_Tiles.mipmapCount; mip++)
                {
                    var pixels = m_Tiles.GetPixelData<byte>(mip);
                    for (int i = 0; i < pixels.Length; i++) pixels[i] = 0;
                }
            }
            else
            {
                for (int mip = 0; mip < m_Tiles.mipmapCount; mip++)
                    m_Tiles.SetPixels(new Color[Math.Max(1, width >> mip) * Math.Max(1, height >> mip)], mip);
            }
            Changed();
        }

        /// <summary>The texture holding the tiles (null when creation failed): what draws bind.</summary>
        internal Texture2D Tiles => m_Tiles;

        /// <summary>Sends the texture with its changed tiles, under its handle (materials and
        /// globals that hold it see them, and every later draw does, in order). The whole texture
        /// is sent: the renderer has no upload of a part of a texture yet. 8-bit RGBA texels of
        /// one mip go as they are; other formats and mip chains are copied for the send.</summary>
        void Changed() => m_Tiles.Apply(false, false);

        internal override void OnSamplerChanged()
        {
            base.OnSamplerChanged();
            if (m_Tiles == null) return;
            m_Tiles.filterMode = filterMode;
            m_Tiles.wrapModeU = wrapModeU;
            m_Tiles.wrapModeV = wrapModeV;
            m_Tiles.anisoLevel = anisoLevel;
        }

        /// <summary>The texel rectangle of a tile at a mip, clipped to the mip; false when the tile
        /// is outside it.</summary>
        bool TileRect(int tileX, int tileY, int miplevel, out int x, out int y, out int w, out int h)
        {
            x = y = w = h = 0;
            if (m_Tiles == null || miplevel < 0 || miplevel >= m_Tiles.mipmapCount || tileX < 0 || tileY < 0) return false;
            int mipWidth = Math.Max(1, m_Width >> miplevel), mipHeight = Math.Max(1, m_Height >> miplevel);
            x = tileX * m_TileWidth;
            y = tileY * m_TileHeight;
            if (x >= mipWidth || y >= mipHeight) return false;
            w = Math.Min(m_TileWidth, mipWidth - x);
            h = Math.Min(m_TileHeight, mipHeight - y);
            return true;
        }

        public void UpdateTile(int tileX, int tileY, int miplevel, Color32[] data)
        {
            if (!TileRect(tileX, tileY, miplevel, out int x, out int y, out int w, out int h)) return;
            if (data == null || data.Length < w * h) throw new ArgumentException("SparseTexture.UpdateTile: the data is smaller than the tile.");
            var colors = data.Length == w * h ? data : data.AsSpan(0, w * h).ToArray();
            m_Tiles.SetPixels32(x, y, w, h, colors, miplevel);
            Changed();
            IncrementUpdateCount();
        }

        public void UpdateTileRaw(int tileX, int tileY, int miplevel, byte[] data)
        {
            if (!TileRect(tileX, tileY, miplevel, out int x, out int y, out int w, out int h)) return;
            int texel = (int)GraphicsFormatUtility.GetBlockSize(m_GraphicsFormat);
            int mipWidth = Math.Max(1, m_Width >> miplevel);
            // No data unloads the tile: its texels are zero again.
            if (data != null && data.Length < w * h * texel) throw new ArgumentException("SparseTexture.UpdateTileRaw: the data is smaller than the tile.");
            if (m_Rgba8)
            {
                var colors = new Color32[w * h];
                if (data != null)
                    for (int row = 0; row < h; row++)
                        for (int col = 0; col < w; col++)
                        {
                            int at = (row * w + col) * 4;
                            colors[row * w + col] = new Color32(data[at], data[at + 1], data[at + 2], data[at + 3]);
                        }
                m_Tiles.SetPixels32(x, y, w, h, colors, miplevel);
                Changed();
                IncrementUpdateCount();
                return;
            }
            if (m_UsesPixelData)
            {
                var pixels = m_Tiles.GetPixelData<byte>(miplevel);
                for (int row = 0; row < h; row++)
                {
                    int target = ((y + row) * mipWidth + x) * texel;
                    for (int i = 0; i < w * texel; i++) pixels[target + i] = data != null ? data[row * w * texel + i] : (byte)0;
                }
                Changed();
                IncrementUpdateCount();
                return;
            }
            var decoded = new Color[w * h];
            if (data != null)
            {
                int channels = Math.Max(1, (int)GraphicsFormatUtility.GetComponentCount(m_GraphicsFormat));
                int channelBytes = Math.Max(1, texel / channels);
                for (int row = 0; row < h; row++)
                    for (int col = 0; col < w; col++)
                    {
                        int at = (row * w + col) * texel;
                        float r = 0f, g = 0f, b = 0f, a = 1f;
                        for (int c = 0; c < channels && c < 4; c++)
                        {
                            int off = at + c * channelBytes;
                            float v = channelBytes == 2
                                ? Math.Max(-1f, BitConverter.ToInt16(data, off) / 32767f)
                                : Math.Max(-1f, (sbyte)data[off] / 127f);
                            if (c == 0) r = v;
                            else if (c == 1) g = v;
                            else if (c == 2) b = v;
                            else a = v;
                        }
                        decoded[row * w + col] = new Color(r, g, b, a);
                    }
            }
            m_Tiles.SetPixels(x, y, w, h, decoded, miplevel);
            Changed();
            IncrementUpdateCount();
        }

        public void UnloadTile(int tileX, int tileY, int miplevel) => UpdateTileRaw(tileX, tileY, miplevel, null);

        internal override void OnEngineDestroy()
        {
            base.OnEngineDestroy();
            if (m_Tiles != null) DestroyImmediate(m_Tiles);
            m_Tiles = null;
        }
    }
}
