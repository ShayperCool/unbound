using System;
using System.Runtime.InteropServices;
using System.Text.Json;
using Unbound.Runtime;
using Unity.Collections.LowLevel.Unsafe;

namespace UnityEngine
{
    public sealed partial class Texture2D
    {
        bool SourceCrunch => m_SourceFormat is TextureFormat f && BlockFormats.IsCrunch(f);
        // Compact AssetBundle Crunch textures unpack directly into native GPU blocks during
        // bundle load so both desktop and mobile upload compressed blocks without RGBA32 expansion;
        // desktop hosts can also transcode raw Crunch archives on demand via `texture-crunch-blocks`.
        bool CanUploadSourceBlocks =>
            SourceBlocks && (!SourceCrunch
                || (m_CrunchPreUnpacked && m_CrunchBlocks != null)
                || (!Application.isMobilePlatform && Native.IsReady && !CrunchArchive().IsEmpty));
        byte[] m_CrunchBlocks { get => m_State.m_CrunchBlocks; set => m_State.m_CrunchBlocks = value; }
        ulong m_CrunchHash { get => m_State.m_CrunchHash; set => m_State.m_CrunchHash = value; }
        int m_CrunchArchiveLength { get => m_State.m_CrunchArchiveLength; set => m_State.m_CrunchArchiveLength = value; }
        bool m_CrunchPreUnpacked { get => m_State.m_CrunchPreUnpacked; set => m_State.m_CrunchPreUnpacked = value; }

        ReadOnlySpan<byte> CrunchArchive()
        {
            var raw = m_Store ?? SourceRawData() ?? Array.Empty<byte>();
            return new ReadOnlySpan<byte>(raw, 0, m_CrunchArchiveLength >= 0 ? m_CrunchArchiveLength : raw.Length);
        }

        static bool MatchesPreUnpackedCrunch(TextureFormat source, TextureFormat blocks) => (source, blocks) switch
        {
            (TextureFormat.DXT1Crunched, TextureFormat.DXT1) => true,
            (TextureFormat.DXT5Crunched, TextureFormat.DXT5) => true,
            (TextureFormat.ETC_RGB4Crunched, TextureFormat.ETC_RGB4 or TextureFormat.ETC2_RGB) => true,
            (TextureFormat.ETC2_RGBA8Crunched, TextureFormat.ETC2_RGBA8) => true,
            _ => false,
        };

        void ResetCrunch()
        {
            m_CrunchBlocks = null;
            m_CrunchHash = 0;
            m_CrunchArchiveLength = -1;
            m_CrunchPreUnpacked = false;
        }

        byte[] CrunchBlocks()
        {
            if (m_CrunchPreUnpacked && m_CrunchBlocks != null) return m_CrunchBlocks;
            var archive = CrunchArchive();
            ulong hash = BlockFormats.Fnv1a(archive);
            if (m_CrunchBlocks != null && hash == m_CrunchHash) return m_CrunchBlocks;
            if (archive.IsEmpty) throw new UnityException("Texture has no Crunch archive. Load a complete archive before reading or uploading pixels.");
            m_CrunchBlocks = DecodeCrunchArchive(archive);
            m_CrunchHash = hash;
            return m_CrunchBlocks;
        }

        byte[] DecodeCrunchArchive(ReadOnlySpan<byte> archive)
        {
            var json = Native.Call("texture-crunch-blocks", JsonSerializer.Serialize(new { data = Convert.ToBase64String(archive) }));
            using var doc = JsonDocument.Parse(json);
            var r = doc.RootElement;
            if (r.GetProperty("format").GetInt32() != (int)m_SourceFormat.Value
                || r.GetProperty("width").GetInt32() != m_Width || r.GetProperty("height").GetInt32() != m_Height
                || r.GetProperty("mips").GetInt32() != m_SourceMips)
                throw new UnityException("Crunch archive dimensions, format or mip count differ from the texture.");
            return Convert.FromBase64String(r.GetProperty("blocks").GetString());
        }

        void EnterCrunchStore()
        {
            var raw = CrunchArchive().ToArray();
            m_CrunchPreUnpacked = false;
            var offsets = new int[m_SourceMips + 1];
            for (int mip = 0; mip < m_SourceMips; mip++) offsets[mip + 1] = checked(offsets[mip] + SourceLevelSize(mip));
            m_CrunchArchiveLength = raw.Length;
            // Measured views use the archive pointer with decoded-block lengths. Padding keeps
            // those lengths memory-safe; bytes beyond the archive are unmeasured and zero here.
            var store = new byte[Math.Max(raw.Length, offsets[^1])];
            raw.CopyTo(store, 0);
            m_Raw = null;
            m_SourceRaw = store;
            m_Store = store;
            m_StoreOffsets = offsets;
            m_StorePin = GCHandle.Alloc(store, GCHandleType.Pinned);
            m_StoreSafety = AtomicSafetyHandle.Create();
        }

        void RefreshCrunchCells()
        {
            var old = m_CrunchBlocks;
            var blocks = CrunchBlocks();
            if (ReferenceEquals(old, blocks)) return;
            EnsureBlockCells();
            int at = 0;
            for (int mip = 0; mip < m_SourceMips; mip++)
            {
                int size = SourceLevelSize(mip);
                DecodeBlockLevel(new ReadOnlySpan<byte>(blocks, at, size), mip);
                at += size;
            }
        }

        void LoadCrunch(ReadOnlySpan<byte> data)
        {
            var blocks = DecodeCrunchArchive(data);
            LeaveStore();
            m_Raw = null;
            m_SourceRaw = data.ToArray();
            m_CrunchArchiveLength = data.Length;
            m_CrunchPreUnpacked = false;
            m_CrunchBlocks = blocks;
            m_CrunchHash = BlockFormats.Fnv1a(data);
            DecodeAllBlocks();
        }

        void ThrowIfCrunchPixels()
        {
            if (SourceCrunch) throw new ArgumentException($"Texture2D.GetPixels: texture is crunch compressed while this function does not support crunched textures. You can disable crunch compression in the Texture Import Settings. (Texture '{name}')");
        }
    }
}
