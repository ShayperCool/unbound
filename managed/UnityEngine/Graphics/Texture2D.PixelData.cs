using System;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;

namespace UnityEngine
{
    public sealed partial class Texture2D
    {
        /// <summary>Once a script asks for <see cref="GetPixelData{T}"/>: the whole mip chain in the
        /// texture's format, one level after another as Unity stores it. It is then the texture's
        /// pixels: every reader and writer goes through it, so a view sees later writes and writes
        /// through a view are what the texture holds, until the texture is recreated, loses its
        /// CPU copy (its views stay valid over the bytes: <see cref="RetireStore"/>) or an engine
        /// path takes the cells back.</summary>
        byte[] m_Store { get => m_State.m_Store; set => m_State.m_Store = value; }
        int[] m_StoreOffsets { get => m_State.m_StoreOffsets; set => m_State.m_StoreOffsets = value; }
        GCHandle m_StorePin { get => m_State.m_StorePin; set => m_State.m_StorePin = value; }
        AtomicSafetyHandle m_StoreSafety { get => m_State.m_StoreSafety; set => m_State.m_StoreSafety = value; }
        /// <summary>The safety handle and pin of a store whose views outlive it (<see cref="RetireStore"/>).</summary>
        AtomicSafetyHandle m_RetiredSafety { get => m_State.m_RetiredSafety; set => m_State.m_RetiredSafety = value; }
        GCHandle m_RetiredPin { get => m_State.m_RetiredPin; set => m_State.m_RetiredPin = value; }

        /// <summary>The stored bytes of a mip level (no copy, as in Unity).</summary>
        public unsafe NativeArray<T> GetPixelData<T>(int mipLevel) where T : struct
        {
            RequireReadable(pixels: !SourceBlocks, decodeRaw: false);
            if (!ValidMip(mipLevel)) throw PixelDataTransfer.InvalidMipLevel(mipLevel, m_MipCount);
            EnterStore();
            int size = UnsafeUtility.SizeOf<T>();
            var array = NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<T>(
                (byte*)m_StorePin.AddrOfPinnedObject() + m_StoreOffsets[mipLevel], (m_StoreOffsets[mipLevel + 1] - m_StoreOffsets[mipLevel]) / size, Allocator.None);
            NativeArrayUnsafeUtility.SetAtomicSafetyHandle(ref array, m_StoreSafety);
            return array;
        }

        int TexelBytes => Texture2DTexels.TexelBytes(m_Format);

        void CheckStoreRead() { if (m_Store != null) AtomicSafetyHandle.CheckReadAndThrow(m_StoreSafety); }
        void CheckStoreWrite() { if (m_Store != null) AtomicSafetyHandle.CheckWriteAndThrow(m_StoreSafety); }

        Span<byte> StoreTexel(int mip, int i) => new Span<byte>(m_Store, m_StoreOffsets[mip] + i * TexelBytes, TexelBytes);

        void EnterStore()
        {
            if (m_Store != null) return;
            if (SourceCrunch) { EnterCrunchStore(); return; }
            if (SourceBlocks)
            {
                // The views of a compressed texture are its blocks: the store is the texture's own
                // block array, so writes through views stay with the texture.
                var raw = SourceRawData();
                var levels = new int[m_SourceMips + 1];
                for (int mip = 0; mip < m_SourceMips; mip++) levels[mip + 1] = checked(levels[mip] + SourceLevelSize(mip));
                if (raw == null || raw.Length < levels[^1])
                    throw new UnityException($"Texture '{name}' has incomplete compressed data.");
                EnsureBlockCells();
                HashBlockCells(raw);
                m_Store = raw;
                m_StoreOffsets = levels;
                m_StorePin = GCHandle.Alloc(raw, GCHandleType.Pinned);
                m_StoreSafety = AtomicSafetyHandle.Create();
                return;
            }
            if (m_SourceFormat != null || !Texture2DTexels.Coded(m_Format))
                throw new UnityException($"Unbound: Texture2D.GetPixelData of a {format} texture is not supported.");
            var offsets = new int[m_MipCount + 1];
            for (int mip = 0; mip < m_MipCount; mip++) offsets[mip + 1] = checked(offsets[mip] + RawMipSize(mip));
            byte[] data;
            if (m_Raw != null && m_Pixels == null && m_Hdr == null && m_Raw.Length >= offsets[^1])
            {
                data = m_Raw.Length == offsets[^1] ? m_Raw : m_Raw.AsSpan(0, offsets[^1]).ToArray();
                m_Raw = null;
            }
            else
            {
                if (m_Raw != null) DecodeRaw();
                data = new byte[offsets[^1]];
                for (int mip = 0; mip < m_MipCount; mip++) EncodeLevel(mip).CopyTo(data, offsets[mip]);
            }
            m_Pixels = null;
            m_Hdr = null;
            m_Raw = null;
            m_MipPixels = null;
            m_MipHdr = null;
            m_Store = data;
            m_StoreOffsets = offsets;
            m_StorePin = GCHandle.Alloc(data, GCHandleType.Pinned);
            m_StoreSafety = AtomicSafetyHandle.Create();
        }

        /// <summary>The cells take the store's texels; the store stays the texture's pixels.</summary>
        void SyncFromStore()
        {
            // Blocks are not cells: the pixels stay what the import's blocks decode to.
            if (m_Store == null || SourceBlocks) return;
            CheckStoreRead();
            var store = m_Store;
            m_Store = null;
            try
            {
                if (Texture2DTexels.FloatStored(m_Format))
                {
                    m_Hdr ??= new Color[m_Width * m_Height];
                    m_Pixels = null;
                }
                else m_Pixels ??= new Color32[m_Width * m_Height];
                for (int mip = 0; mip < m_MipCount; mip++)
                    DecodeLevel(new ReadOnlySpan<byte>(store, m_StoreOffsets[mip], m_StoreOffsets[mip + 1] - m_StoreOffsets[mip]), mip);
            }
            finally
            {
                m_Store = store;
            }
        }

        /// <summary>Back to the cells: views of the store end.</summary>
        void LeaveStore()
        {
            if (m_Store == null) return;
            TexturePixelStore.Complete(m_StoreSafety);
            SyncFromStore();
            ReleaseStore();
        }

        /// <summary>Ends the store and every view of the texture, kept ones included: the
        /// texture is recreated or destroyed.</summary>
        void ReleaseStore()
        {
            ReleaseLiveStore();
            TexturePixelStore.Release(ref m_State.m_RetiredSafety, ref m_State.m_RetiredPin);
        }

        /// <summary>Ends the store and its views; views kept by <see cref="RetireStore"/> stay.</summary>
        void ReleaseLiveStore()
        {
            TexturePixelStore.Release(ref m_State.m_StoreSafety, ref m_State.m_StorePin);
            m_Store = null;
            m_StoreOffsets = null;
        }

        /// <summary>
        /// The store stops being the texture's pixels, while the views handed out stay valid
        /// over its bytes: the Editor keeps the views of a texture that
        /// <c>Apply(…, makeNoLongerReadable: true)</c> made unreadable (Unity 6000.0.71f1,
        /// tests/projects/textureraw `unreadable.old_raw`, `unreadable.old_pixel`: readable).
        /// Unbound's choices, not measured: the kept views end when the texture is recreated
        /// or destroyed (their memory goes with it), and they read the bytes they had, which
        /// are the unreadable texture's raw data (an uncompressed texture's
        /// <see cref="m_UnreadableRaw"/> is the same array; a block-compressed texture's views
        /// are its blocks), so a write through a kept view shows in <c>GetRawTextureData()</c>
        /// until an engine copy into the texture replaces that data.
        /// </summary>
        void RetireStore()
        {
            if (m_Store == null) return;
            TexturePixelStore.Complete(m_StoreSafety);
            TexturePixelStore.Release(ref m_State.m_RetiredSafety, ref m_State.m_RetiredPin);
            m_RetiredSafety = m_StoreSafety;
            m_RetiredPin = m_StorePin;
            m_StoreSafety = default;
            m_StorePin = default;
            m_Store = null;
            m_StoreOffsets = null;
        }
    }
}

namespace Unbound.Runtime
{
    internal static class TexturePixelStore
    {
        internal static void Complete(AtomicSafetyHandle safety)
        {
            if (safety.versionNode == IntPtr.Zero) return;
            if (Jobs.JobSystem.IsExecutingJob)
                throw new InvalidOperationException("Texture pixel storage cannot be reclaimed from a job.");
            AtomicSafetyHandle.EnforceAllBufferJobsHaveCompleted(safety);
        }

        internal static void Release(ref AtomicSafetyHandle safety, ref GCHandle pin)
        {
            Complete(safety);
            if (safety.versionNode != IntPtr.Zero) AtomicSafetyHandle.Release(safety);
            safety = default;
            if (pin.IsAllocated) pin.Free();
        }
    }
}
