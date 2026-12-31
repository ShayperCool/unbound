using System;
using Unbound.Runtime;

namespace UnityEngine
{
    public sealed partial class Texture2D
    {
        internal Object CloneObject()
        {
            if (CellStore)
            {
                CheckStoreRead();
            }
            else
            {
                SyncFromStore();
                RefreshBlockCells();
            }
            // A block-compressed texture's copy takes its blocks (written ones included).
            bool preUnpackedCrunch = SourceCrunch && m_CrunchPreUnpacked && m_CrunchBlocks != null;
            var blocks = preUnpackedCrunch
                ? m_SourceRaw
                : SourceCrunch ? CrunchArchive().ToArray() : SourceBlocks ? CurrentBlocks() : m_SourceRaw;
            if (m_Pixels == null && m_Hdr == null && m_Raw == null && !CellStore && m_AssetGuid != null)
                FetchImportedPixels();

            // A clone uploads its ordinary source snapshot even before the source's Apply.
            // The accounting for clones of pending ASTC storage is unmeasured.
            bool pendingAstcStorage = m_AstcMemoryPendingUpload
                || (m_ResizeMemoryPendingApply && BlockFormats.IsAstc(format));
            var copy = new Texture2D
            {
                m_Width = m_Width,
                m_Height = m_Height,
                m_Format = m_Format,
                m_MipCount = m_MipCount,
                m_GpuMipCount = m_GpuMipCount,
                m_ScriptTextureStorage = m_ScriptTextureStorage && !IsPersistentAsset && !IsExternalTexture
                    && !pendingAstcStorage,
                m_IsReadable = m_IsReadable,
                m_Linear = m_Linear,
                m_UsageMode = m_UsageMode,
                m_SourceFormat = m_SourceFormat,
                m_SourceMips = m_SourceMips,
                m_SourceRaw = Copy(blocks),
                m_CrunchBlocks = preUnpackedCrunch ? Copy(m_CrunchBlocks) : null,
                m_CrunchPreUnpacked = preUnpackedCrunch,
                m_Pixels = Copy(m_Pixels),
                m_Hdr = Copy(m_Hdr),
                m_MipPixels = CopyLevels(m_MipPixels),
                m_MipHdr = CopyLevels(m_MipHdr),
                m_Raw = Copy(CellStore ? m_Store : m_Raw ?? m_UnreadableRaw),
                m_UnreadableRaw = Copy(m_UnreadableRaw),
                alphaIsTransparency = alphaIsTransparency,
                m_IgnoreMipmapLimit = m_IgnoreMipmapLimit,
                m_PixelsDirty = true,
            };
            EnsureImportedMipmapLimitGroup();
            copy.m_MipmapLimitGroupLoaded = true;
            copy.SetMipmapLimitGroupInternal(m_MipmapLimitGroupName);
            copy.SetSamplerQuietly(filterMode, wrapModeU, wrapModeV, wrapModeW, anisoLevel, mipMapBias);
            CopyStreamingTo(copy);
            // A clone uploads its own retained CPU snapshot, including unapplied edits. No
            // asset GUID is copied: later sampler/pixel writes cannot reload or alias the source.
            copy.EnsureUploaded();
            if (copy.m_NativeHandle == 0)
            {
                Object.DestroyImmediate(copy);
                throw new ArgumentException($"Instantiating texture '{name}' is not supported because its retained pixel data is unavailable.");
            }
            if (m_Pixels != null || m_Hdr != null || m_Raw != null) DropIfNotReadable();
            return copy;
        }

        static T[] Copy<T>(T[] source) => source == null ? null : (T[])source.Clone();

        static T[][] CopyLevels<T>(T[][] source)
        {
            if (source == null) return null;
            var copy = new T[source.Length][];
            for (int mip = 0; mip < source.Length; mip++) copy[mip] = Copy(source[mip]);
            return copy;
        }
    }
}
