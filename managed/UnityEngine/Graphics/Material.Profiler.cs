using System;
using System.Collections.Generic;
using System.Text;
using UnityEngine.Rendering;
using Unbound.Runtime;

namespace UnityEngine
{
    public partial class Material
    {
        // Material property storage, keyword and pass accounting measured in
        // tests/projects/materialmemory and tests/projects/profilermemoryrest (Unity 6000.0.71f1).
        const long ProfilerKeyBytes = 12;
        const long ProfilerInitialPropertyStateBytes = 416;
        const long ProfilerPersistentBaseReductionBytes = 1224;
        const long ProfilerKeywordSlotBytes = 40;
        const int ProfilerKeywordInlineBytes = 31;
        const long ProfilerDisabledPassSlotBytes = 4;

        enum ProfilerStorage : byte { Initialized, Pending, DrawPrepared }

        internal sealed class ProfilerExtraState
        {
            internal Dictionary<ShaderProfilerKey, int> Entries;
            internal bool HasCustomEntries;
            internal int KeyCapacity;
            internal long ValueBytes;
            internal long ValueCapacity;
            internal bool HasMaxType;
            internal ShaderProfilerPropertyType MaxType;

            internal HashSet<string> ValidKeywords;
            internal HashSet<string> InvalidKeywords;
            internal int ValidCapacity;
            internal int ValidExtraCapacity;
            internal int InvalidCapacity;
            internal int SharedInvalidCapacity;

            internal HashSet<string> DisabledPasses;
            internal int DisabledPassCapacity;
        }

        internal bool HasPendingProfilerStorage => m_State.m_ProfilerStorage == ProfilerStorage.Pending;

        internal void RealizeProfilerPropertyStorage()
        {
            if (HasPendingProfilerStorage)
                m_State.m_ProfilerStorage = ProfilerStorage.Initialized;
        }

        internal void PrepareProfilerDraw()
        {
            if (m_State.m_ProfilerStorage == ProfilerStorage.Pending)
                m_State.m_ProfilerStorage = ProfilerStorage.DrawPrepared;
        }

        internal void TrackProfilerBlockSource(Material source)
        {
            m_State.m_ProfilerBlockSource = source.m_State.m_ProfilerStorage == ProfilerStorage.Pending ? source : null;
        }

        internal void MarkProfilerDrawEmitted()
        {
            PrepareProfilerDraw();
            var source = m_State.m_ProfilerBlockSource;
            if (source is null) return;
            m_State.m_ProfilerBlockSource = null;
            source.PrepareProfilerDraw();
        }

        internal void ObserveProfilerPass(int pass, bool allPasses = false, bool useActivePipeline = false)
        {
            if (m_State.m_ProfilerStorage != ProfilerStorage.Pending) return;
            bool? usable = m_Shader != null ? m_Shader.ProfilerPassAvailable(pass, allPasses, useActivePipeline) : null;
            if (usable == true) RealizeProfilerPropertyStorage();
            else if (!usable.HasValue) PrepareProfilerDraw();
        }

        void StartMeasuringPropertyStorage()
        {
            if (Compat.MaterialScalarMemoryMeasured && !IsPersistentAsset
                && m_Shader != null && m_Shader.ProfilerPropertyLayout is not null && m_Keywords.Count == 0)
            {
                m_State.m_ProfilerLayoutVersion = m_Shader.ProfilerLayoutVersion;
                m_State.m_ProfilerPersistent = false;
                m_State.m_ProfilerStorage = ProfilerStorage.Initialized;
                m_State.m_ProfilerState = null;
            }
        }

        void StartMeasuringCopiedMaterial(Material source, bool pending)
        {
            if (!Compat.MaterialScalarMemoryMeasured || IsPersistentAsset || !source.TryGetProfilerPropertyLayout(out _)
                || m_Shader == null || m_Shader.ProfilerPropertyLayout is null)
                return;
            m_State.m_ProfilerLayoutVersion = m_Shader.ProfilerLayoutVersion;
            m_State.m_ProfilerPersistent = false;
            m_State.m_ProfilerStorage = pending || m_Parent != null ? ProfilerStorage.Pending : ProfilerStorage.Initialized;
            m_State.m_ProfilerState = null;
            var srcExtra = source.m_State.m_ProfilerState;
            if (srcExtra == null) return;
            int validCount = srcExtra.ValidKeywords?.Count ?? 0;
            int invalidCount = srcExtra.InvalidKeywords?.Count ?? 0;
            int disabledCount = srcExtra.DisabledPasses?.Count ?? 0;
            if (validCount == 0 && invalidCount == 0 && srcExtra.ValidExtraCapacity == 0 && disabledCount == 0)
                return;
            var dst = EnsureProfilerExtra();
            if (validCount > 0)
            {
                dst.ValidKeywords = new HashSet<string>(srcExtra.ValidKeywords, StringComparer.Ordinal);
                dst.ValidCapacity = validCount;
            }
            dst.ValidExtraCapacity = srcExtra.ValidExtraCapacity;
            if (invalidCount > 0)
            {
                dst.InvalidKeywords = new HashSet<string>(srcExtra.InvalidKeywords, StringComparer.Ordinal);
                dst.InvalidCapacity = invalidCount;
                dst.SharedInvalidCapacity = IsPersistentAsset ? 0 : invalidCount;
            }
            if (disabledCount > 0)
            {
                dst.DisabledPasses = new HashSet<string>(srcExtra.DisabledPasses, StringComparer.OrdinalIgnoreCase);
                dst.DisabledPassCapacity = IsPersistentAsset ? 0 : disabledCount;
            }
        }

        void StartMeasuringSerializedMaterial(List<string> yamlValidKeywords, List<string> yamlInvalidKeywords, bool hasLegacyKeywords)
        {
            if (!Compat.MaterialScalarMemoryMeasured || !IsPersistentAsset
                || m_Shader == null || m_Shader.ProfilerPropertyLayout is null)
            {
                StopMeasuringPropertyStorage();
                return;
            }
            var decl = KeywordDeclarations;
            if (hasLegacyKeywords && decl == null)
            {
                StopMeasuringPropertyStorage();
                return;
            }
            m_State.m_ProfilerLayoutVersion = m_Shader.ProfilerLayoutVersion;
            m_State.m_ProfilerPersistent = true;
            m_State.m_ProfilerStorage = ProfilerStorage.Pending;
            m_State.m_ProfilerState = null;

            bool hasKeywords = m_Keywords.Count > 0;
            bool hasDisabled = m_DisabledPasses != null && m_DisabledPasses.Count > 0;
            if (!hasKeywords && !hasDisabled) return;

            var extra = EnsureProfilerExtra();
            if (hasKeywords)
            {
                if (decl != null)
                {
                    foreach (var k in m_Keywords)
                    {
                        if (string.IsNullOrEmpty(k)) continue;
                        if (decl.IndexOf(k) >= 0)
                            (extra.ValidKeywords ??= new HashSet<string>(StringComparer.Ordinal)).Add(k);
                        else
                            (extra.InvalidKeywords ??= new HashSet<string>(StringComparer.Ordinal)).Add(k);
                    }
                }
                else
                {
                    if (yamlValidKeywords != null)
                        foreach (var k in yamlValidKeywords)
                            (extra.ValidKeywords ??= new HashSet<string>(StringComparer.Ordinal)).Add(k);
                    if (yamlInvalidKeywords != null)
                        foreach (var k in yamlInvalidKeywords)
                            (extra.InvalidKeywords ??= new HashSet<string>(StringComparer.Ordinal)).Add(k);
                }
                int validCount = extra.ValidKeywords?.Count ?? 0;
                int invalidCount = extra.InvalidKeywords?.Count ?? 0;
                extra.ValidCapacity = validCount;
                extra.ValidExtraCapacity = validCount;
                extra.InvalidCapacity = invalidCount;
                extra.SharedInvalidCapacity = IsPersistentAsset ? 0 : invalidCount;
            }
            if (hasDisabled)
            {
                extra.DisabledPasses = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                for (int i = 0; i < m_DisabledPasses.Count; i++)
                    extra.DisabledPasses.Add(m_DisabledPasses[i]);
                extra.DisabledPassCapacity = IsPersistentAsset ? 0 : extra.DisabledPasses.Count;
            }
        }

        void ClearProfilerPropertyStorage()
        {
            if (!m_State.m_ProfilerLayoutVersion.HasValue) return;
            if (m_State.m_ProfilerStorage == ProfilerStorage.DrawPrepared || m_State.m_ProfilerPersistent != IsPersistentAsset)
            {
                StopMeasuringPropertyStorage();
                return;
            }
            m_State.m_ProfilerStorage = ProfilerStorage.Pending;
            var extra = m_State.m_ProfilerState;
            if (extra == null) return;
            extra.Entries = null;
            extra.HasCustomEntries = false;
            extra.KeyCapacity = 0;
            extra.ValueBytes = 0;
            extra.ValueCapacity = 0;
            extra.HasMaxType = false;
            extra.MaxType = default;
        }

        void StopMeasuringPropertyStorage()
        {
            if (!m_State.m_ProfilerLayoutVersion.HasValue) return;
            m_State.m_ProfilerLayoutVersion = null;
            m_State.m_ProfilerPersistent = false;
            m_State.m_ProfilerState = null;
            m_State.m_ProfilerStorage = ProfilerStorage.Initialized;
        }

        ProfilerExtraState EnsureProfilerExtra() => m_State.m_ProfilerState ??= new ProfilerExtraState();

        ProfilerExtraState EnsureCustomEntries(ShaderProfilerLayout layout)
        {
            var extra = EnsureProfilerExtra();
            if (extra.HasCustomEntries) return extra;
            extra.Entries = new Dictionary<ShaderProfilerKey, int>(layout.Entries);
            extra.HasCustomEntries = true;
            extra.KeyCapacity = Math.Max(extra.KeyCapacity, layout.KeyCount);
            extra.ValueBytes = layout.TotalBytes;
            extra.ValueCapacity = Math.Max(extra.ValueCapacity, layout.TotalBytes);
            extra.HasMaxType = layout.HasMaxType;
            extra.MaxType = layout.MaxType;
            return extra;
        }

        static int PropertyByteSize(ShaderProfilerPropertyType type) => type switch
        {
            ShaderProfilerPropertyType.Float => 4,
            ShaderProfilerPropertyType.Int => 4,
            ShaderProfilerPropertyType.Vector => 16,
            ShaderProfilerPropertyType.Matrix => 64,
            ShaderProfilerPropertyType.Texture => 36,
            ShaderProfilerPropertyType.ConstantBuffer => 12,
            ShaderProfilerPropertyType.Buffer => 4,
            _ => 0,
        };

        void RecordProfilerPropertyWrite(int nameID, ShaderProfilerPropertyType type, int elementCount = 1)
        {
            if (!m_State.m_ProfilerLayoutVersion.HasValue) return;
            if (!TryGetProfilerPropertyLayout(out var layout)) return;
            if (elementCount <= 0) return;

            var key = new ShaderProfilerKey(type, nameID);
            var extra = m_State.m_ProfilerState;
            if (extra == null || !extra.HasCustomEntries)
            {
                if (layout.Entries.ContainsKey(key)) return;
            }
            else if (extra.Entries.ContainsKey(key))
            {
                return;
            }

            string name = Shader.IdToName(nameID);
            if (name == null)
            {
                StopMeasuringPropertyStorage();
                return;
            }
            if (type == ShaderProfilerPropertyType.Vector && elementCount == 1
                && name.Length > 3 && name.EndsWith("_ST", StringComparison.Ordinal))
            {
                RecordProfilerTextureWrite(Shader.PropertyToID(name.Substring(0, name.Length - 3)));
                return;
            }

            extra = EnsureCustomEntries(layout);
            InsertProfilerEntry(extra, key, PropertyByteSize(type) * elementCount);
        }

        void RecordProfilerTextureWrite(int nameID)
        {
            if (!m_State.m_ProfilerLayoutVersion.HasValue) return;
            if (!TryGetProfilerPropertyLayout(out var layout)) return;

            var texKey = new ShaderProfilerKey(ShaderProfilerPropertyType.Texture, nameID);
            var extra = m_State.m_ProfilerState;
            if (extra == null || !extra.HasCustomEntries)
            {
                if (layout.Entries.ContainsKey(texKey)) return;
            }
            else if (extra.Entries.ContainsKey(texKey))
            {
                return;
            }

            if (Shader.IdToName(nameID) == null)
            {
                StopMeasuringPropertyStorage();
                return;
            }

            extra = EnsureCustomEntries(layout);
            foreach (int companionId in Shader.TextureCompanionIds(nameID))
                InsertProfilerEntry(extra, new ShaderProfilerKey(ShaderProfilerPropertyType.Vector, companionId), 16);
            InsertProfilerEntry(extra, texKey, 36);
        }

        void RecordProfilerArrayWrite<T>(int nameID, int count)
        {
            if (!m_State.m_ProfilerLayoutVersion.HasValue) return;
            RealizeProfilerPropertyStorage();
            ShaderProfilerPropertyType type;
            if (typeof(T) == typeof(float)) type = ShaderProfilerPropertyType.Float;
            else if (typeof(T) == typeof(Vector4)) type = ShaderProfilerPropertyType.Vector;
            else if (typeof(T) == typeof(Matrix4x4)) type = ShaderProfilerPropertyType.Matrix;
            else { StopMeasuringPropertyStorage(); return; }
            RecordProfilerPropertyWrite(nameID, type, count);
        }

        static void InsertProfilerEntry(ProfilerExtraState extra, ShaderProfilerKey key, int byteSize)
        {
            if (extra.Entries.ContainsKey(key)) return;
            bool isAppend = !extra.HasMaxType || key.Type >= extra.MaxType;
            extra.Entries[key] = byteSize;
            if (!extra.HasMaxType || key.Type > extra.MaxType)
            {
                extra.MaxType = key.Type;
                extra.HasMaxType = true;
            }
            extra.ValueBytes += byteSize;
            extra.KeyCapacity = GrowDoubling(extra.KeyCapacity, extra.Entries.Count);
            if (isAppend)
                extra.ValueCapacity = Math.Max(extra.ValueCapacity, extra.ValueBytes);
            else if (extra.ValueBytes > extra.ValueCapacity)
                extra.ValueCapacity = Math.Max(extra.ValueCapacity * 2, extra.ValueBytes);
        }

        void RecordProfilerEnableKeyword(string keyword)
        {
            if (!m_State.m_ProfilerLayoutVersion.HasValue) return;
            if (string.IsNullOrEmpty(keyword)) { StopMeasuringPropertyStorage(); return; }
            var decl = KeywordDeclarations;
            if (decl == null) { StopMeasuringPropertyStorage(); return; }

            var extra = EnsureProfilerExtra();
            if (decl.IndexOf(keyword) >= 0)
            {
                var valid = extra.ValidKeywords ??= new HashSet<string>(StringComparer.Ordinal);
                if (valid.Add(keyword))
                    extra.ValidCapacity = GrowDoubling(extra.ValidCapacity, valid.Count);
            }
            else
            {
                var invalid = extra.InvalidKeywords ??= new HashSet<string>(StringComparer.Ordinal);
                if (invalid.Add(keyword))
                {
                    extra.InvalidCapacity = GrowDoubling(extra.InvalidCapacity, invalid.Count);
                    if (!IsPersistentAsset)
                        extra.SharedInvalidCapacity = Math.Max(extra.SharedInvalidCapacity, invalid.Count);
                }
            }
        }

        void RecordProfilerDisableKeyword(string keyword)
        {
            if (!m_State.m_ProfilerLayoutVersion.HasValue || string.IsNullOrEmpty(keyword)) return;
            var extra = m_State.m_ProfilerState;
            if (extra == null) return;
            extra.ValidKeywords?.Remove(keyword);
            extra.InvalidKeywords?.Remove(keyword);
        }

        void RecordProfilerEnabledLocalKeywords(ShaderDeclarations declarations)
        {
            if (!m_State.m_ProfilerLayoutVersion.HasValue) return;
            if (declarations == null)
            {
                if (m_Keywords.Count != 0) StopMeasuringPropertyStorage();
                return;
            }
            var extra = EnsureProfilerExtra();
            var valid = extra.ValidKeywords ??= new HashSet<string>(StringComparer.Ordinal);
            valid.Clear();
            foreach (var k in m_Keywords)
                if (declarations.IndexOf(k) >= 0) valid.Add(k);
            extra.ValidCapacity = GrowDoubling(extra.ValidCapacity, valid.Count);
        }

        void RecordProfilerPassToggle(string passName, bool enabled)
        {
            if (!m_State.m_ProfilerLayoutVersion.HasValue || passName == null) return;
            var extra = EnsureProfilerExtra();
            if (!enabled)
            {
                var disabled = extra.DisabledPasses ??= new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                if (disabled.Add(passName) && !IsPersistentAsset)
                    extra.DisabledPassCapacity = GrowDoubling(extra.DisabledPassCapacity, disabled.Count);
            }
            else
            {
                extra.DisabledPasses?.Remove(passName);
            }
        }

        void RecordProfilerShaderSwap(Shader previousShader, Shader nextShader)
        {
            if (!m_State.m_ProfilerLayoutVersion.HasValue) return;
            if (m_State.m_ProfilerStorage == ProfilerStorage.DrawPrepared || m_State.m_ProfilerPersistent != IsPersistentAsset
                || !Compat.MaterialScalarMemoryMeasured || nextShader == null || nextShader.ProfilerPropertyLayout is not { } nextLayout)
            {
                StopMeasuringPropertyStorage();
                return;
            }
            int prevKeyCap = 0;
            long prevValCap = 0;
            var existing = m_State.m_ProfilerState;
            if (existing != null && existing.HasCustomEntries)
            {
                prevKeyCap = existing.KeyCapacity;
                prevValCap = existing.ValueCapacity;
            }
            else if (m_State.m_ProfilerStorage == ProfilerStorage.Initialized
                && previousShader != null && previousShader.ProfilerPropertyLayout is { } prevLayout)
            {
                prevKeyCap = prevLayout.KeyCount;
                prevValCap = prevLayout.TotalBytes;
            }

            var extra = EnsureProfilerExtra();
            extra.Entries = new Dictionary<ShaderProfilerKey, int>(nextLayout.Entries);
            extra.HasCustomEntries = true;
            extra.KeyCapacity = Math.Max(prevKeyCap, nextLayout.KeyCount);
            extra.ValueBytes = nextLayout.TotalBytes;
            extra.ValueCapacity = Math.Max(prevValCap, nextLayout.TotalBytes);
            extra.HasMaxType = nextLayout.HasMaxType;
            extra.MaxType = nextLayout.MaxType;
            m_State.m_ProfilerLayoutVersion = nextShader.ProfilerLayoutVersion;
            m_State.m_ProfilerStorage = ProfilerStorage.Initialized;

            bool hasAnyKeywords = (extra.ValidKeywords?.Count ?? 0) > 0 || (extra.InvalidKeywords?.Count ?? 0) > 0;
            if (!hasAnyKeywords) return;

            var decl = KeywordDeclarations;
            if (decl == null)
            {
                StopMeasuringPropertyStorage();
                return;
            }
            var all = new List<string>();
            if (extra.ValidKeywords != null) all.AddRange(extra.ValidKeywords);
            if (extra.InvalidKeywords != null) all.AddRange(extra.InvalidKeywords);
            extra.ValidKeywords?.Clear();
            extra.InvalidKeywords?.Clear();
            foreach (var k in all)
            {
                if (decl.IndexOf(k) >= 0)
                    (extra.ValidKeywords ??= new HashSet<string>(StringComparer.Ordinal)).Add(k);
                else
                    (extra.InvalidKeywords ??= new HashSet<string>(StringComparer.Ordinal)).Add(k);
            }
            extra.ValidCapacity = Math.Max(extra.ValidCapacity, extra.ValidKeywords?.Count ?? 0);
            extra.InvalidCapacity = Math.Max(extra.InvalidCapacity, extra.InvalidKeywords?.Count ?? 0);
            if (!IsPersistentAsset)
                extra.SharedInvalidCapacity = Math.Max(extra.SharedInvalidCapacity, extra.InvalidKeywords?.Count ?? 0);
        }

        readonly struct ProfilerCopySnapshot
        {
            internal readonly bool Valid;
            internal readonly int OldKeyCap;
            internal readonly long OldValCap;
            internal readonly int OldValidCap;
            internal readonly int OldValidExtraCap;
            internal readonly int OldInvalidCap;
            internal readonly int OldSharedInvalidCap;
            internal readonly int OldDisabledPassCap;

            internal ProfilerCopySnapshot(bool valid, int oldKeyCap, long oldValCap,
                int oldValidCap, int oldValidExtraCap, int oldInvalidCap, int oldSharedInvalidCap, int oldDisabledPassCap)
            {
                Valid = valid;
                OldKeyCap = oldKeyCap;
                OldValCap = oldValCap;
                OldValidCap = oldValidCap;
                OldValidExtraCap = oldValidExtraCap;
                OldInvalidCap = oldInvalidCap;
                OldSharedInvalidCap = oldSharedInvalidCap;
                OldDisabledPassCap = oldDisabledPassCap;
            }
        }

        ProfilerCopySnapshot CaptureProfilerCopySnapshot(Material source)
        {
            if (!TryGetProfilerPropertyLayout(out var dstLayout) || !source.TryGetProfilerPropertyLayout(out _))
                return default;
            int oldKeyCap = 0;
            long oldValCap = 0;
            var extra = m_State.m_ProfilerState;
            if (extra != null && extra.HasCustomEntries)
            {
                oldKeyCap = extra.KeyCapacity;
                oldValCap = extra.ValueCapacity;
            }
            else if (m_State.m_ProfilerStorage == ProfilerStorage.Initialized)
            {
                oldKeyCap = dstLayout.KeyCount;
                oldValCap = dstLayout.TotalBytes;
            }
            return new ProfilerCopySnapshot(
                true,
                oldKeyCap,
                oldValCap,
                extra?.ValidCapacity ?? 0,
                extra?.ValidExtraCapacity ?? 0,
                extra?.InvalidCapacity ?? 0,
                extra?.SharedInvalidCapacity ?? 0,
                extra?.DisabledPassCapacity ?? 0);
        }

        void ApplyProfilerCopyPropertiesFrom(Material source, in ProfilerCopySnapshot snap)
        {
            if (!snap.Valid || !Compat.MaterialScalarMemoryMeasured || m_Shader == null
                || m_Shader.ProfilerPropertyLayout is null || !source.TryGetProfilerPropertyLayout(out var srcLayout))
            {
                StopMeasuringPropertyStorage();
                return;
            }
            source.RealizeProfilerPropertyStorage();
            var srcExtra = source.m_State.m_ProfilerState;
            Dictionary<ShaderProfilerKey, int> entries;
            long valBytes;
            bool hasMax;
            ShaderProfilerPropertyType maxType;
            if (srcExtra != null && srcExtra.HasCustomEntries)
            {
                entries = new Dictionary<ShaderProfilerKey, int>(srcExtra.Entries);
                valBytes = srcExtra.ValueBytes;
                hasMax = srcExtra.HasMaxType;
                maxType = srcExtra.MaxType;
            }
            else
            {
                entries = new Dictionary<ShaderProfilerKey, int>(srcLayout.Entries);
                valBytes = srcLayout.TotalBytes;
                hasMax = srcLayout.HasMaxType;
                maxType = srcLayout.MaxType;
            }

            m_State.m_ProfilerLayoutVersion = m_Shader.ProfilerLayoutVersion;
            m_State.m_ProfilerStorage = ProfilerStorage.Initialized;
            var dst = m_State.m_ProfilerState = new ProfilerExtraState
            {
                Entries = entries,
                HasCustomEntries = true,
                KeyCapacity = Math.Max(snap.OldKeyCap, entries.Count),
                ValueBytes = valBytes,
                ValueCapacity = Math.Max(snap.OldValCap, valBytes),
                HasMaxType = hasMax,
                MaxType = maxType,
                ValidCapacity = snap.OldValidCap,
                ValidExtraCapacity = snap.OldValidExtraCap,
                InvalidCapacity = snap.OldInvalidCap,
                SharedInvalidCapacity = snap.OldSharedInvalidCap,
                DisabledPassCapacity = snap.OldDisabledPassCap,
            };

            int srcValidCount = srcExtra?.ValidKeywords?.Count ?? 0;
            int srcInvalidCount = srcExtra?.InvalidKeywords?.Count ?? 0;
            if (srcValidCount > 0 || srcInvalidCount > 0)
            {
                var decl = KeywordDeclarations;
                if (decl == null) { StopMeasuringPropertyStorage(); return; }
                // Source valid/invalid keyword lists are copied first, then re-validated against this shader.
                dst.ValidCapacity = Math.Max(dst.ValidCapacity, srcValidCount);
                dst.InvalidCapacity = Math.Max(dst.InvalidCapacity, srcInvalidCount);
                if (srcExtra.ValidKeywords != null)
                    foreach (var k in srcExtra.ValidKeywords) ClassifyKeyword(dst, decl, k);
                if (srcExtra.InvalidKeywords != null)
                    foreach (var k in srcExtra.InvalidKeywords) ClassifyKeyword(dst, decl, k);
                dst.ValidCapacity = Math.Max(dst.ValidCapacity, dst.ValidKeywords?.Count ?? 0);
                dst.InvalidCapacity = Math.Max(dst.InvalidCapacity, dst.InvalidKeywords?.Count ?? 0);
                if (!IsPersistentAsset)
                    dst.SharedInvalidCapacity = Math.Max(dst.SharedInvalidCapacity, dst.InvalidKeywords?.Count ?? 0);
            }

            if (srcExtra?.DisabledPasses is { Count: > 0 } srcDisabled)
            {
                dst.DisabledPasses = new HashSet<string>(srcDisabled, StringComparer.OrdinalIgnoreCase);
                if (!IsPersistentAsset)
                    dst.DisabledPassCapacity = Math.Max(dst.DisabledPassCapacity, dst.DisabledPasses.Count);
            }
        }

        void RecordProfilerCopyMatchingPropertiesFrom(Material source)
        {
            if (!TryGetProfilerPropertyLayout(out _) || !source.TryGetProfilerPropertyLayout(out _))
            {
                StopMeasuringPropertyStorage();
                return;
            }
            RealizeProfilerPropertyStorage();
            var srcExtra = source.m_State.m_ProfilerState;
            int srcValidCount = srcExtra?.ValidKeywords?.Count ?? 0;
            int srcInvalidCount = srcExtra?.InvalidKeywords?.Count ?? 0;
            if (srcValidCount == 0 && srcInvalidCount == 0) return;

            var decl = KeywordDeclarations;
            if (decl == null) { StopMeasuringPropertyStorage(); return; }

            var dst = EnsureProfilerExtra();
            dst.ValidKeywords?.Clear();
            dst.InvalidKeywords?.Clear();
            if (srcExtra.ValidKeywords != null)
                foreach (var k in srcExtra.ValidKeywords) ClassifyKeyword(dst, decl, k);
            if (srcExtra.InvalidKeywords != null)
                foreach (var k in srcExtra.InvalidKeywords) ClassifyKeyword(dst, decl, k);
            int validCount = dst.ValidKeywords?.Count ?? 0;
            int invalidCount = dst.InvalidKeywords?.Count ?? 0;
            dst.ValidCapacity = Math.Max(dst.ValidCapacity, validCount);
            dst.ValidExtraCapacity = Math.Max(dst.ValidExtraCapacity, validCount);
            dst.InvalidCapacity = Math.Max(dst.InvalidCapacity, invalidCount);
            if (!IsPersistentAsset)
                dst.SharedInvalidCapacity = Math.Max(dst.SharedInvalidCapacity, invalidCount);
        }

        static void ClassifyKeyword(ProfilerExtraState state, ShaderDeclarations decl, string keyword)
        {
            if (decl.IndexOf(keyword) >= 0)
                (state.ValidKeywords ??= new HashSet<string>(StringComparer.Ordinal)).Add(keyword);
            else
                (state.InvalidKeywords ??= new HashSet<string>(StringComparer.Ordinal)).Add(keyword);
        }

        bool TryGetProfilerPropertyLayout(out ShaderProfilerLayout layout)
        {
            if (m_State.m_ProfilerStorage != ProfilerStorage.DrawPrepared
                && m_State.m_ProfilerPersistent == IsPersistentAsset
                && m_State.m_ProfilerLayoutVersion is { } version && m_Shader != null
                && m_Shader.ProfilerLayoutVersion == version && m_Shader.ProfilerPropertyLayout is { } current)
            {
                layout = current;
                return true;
            }
            layout = null;
            return false;
        }

        static long LongKeywordBytes(HashSet<string> keywords)
        {
            if (keywords == null || keywords.Count == 0) return 0;
            long total = 0;
            foreach (var k in keywords)
            {
                int bytes = Encoding.UTF8.GetByteCount(k);
                if (bytes > ProfilerKeywordInlineBytes) total += bytes + 1;
            }
            return total;
        }

        internal long? ProfilerAllocationBytes(int initializedBaseBytes)
        {
            if (!TryGetProfilerPropertyLayout(out var layout)) return null;
            if (m_State.m_ProfilerStorage == ProfilerStorage.DrawPrepared) return null;

            var extra = m_State.m_ProfilerState;
            long keywordBytes = 0;
            long passBytes = 0;
            if (extra != null)
            {
                keywordBytes = (long)(extra.ValidCapacity + extra.ValidExtraCapacity + extra.InvalidCapacity) * ProfilerKeywordSlotBytes
                    + LongKeywordBytes(extra.ValidKeywords)
                    + LongKeywordBytes(extra.InvalidKeywords);
                if (!IsPersistentAsset)
                {
                    keywordBytes += (long)extra.SharedInvalidCapacity * ProfilerKeywordSlotBytes
                        + LongKeywordBytes(extra.InvalidKeywords);
                    passBytes = (long)extra.DisabledPassCapacity * ProfilerDisabledPassSlotBytes;
                }
            }

            if (IsPersistentAsset)
            {
                long persistentBaseBytes = initializedBaseBytes - ProfilerPersistentBaseReductionBytes;
                if (m_State.m_ProfilerStorage == ProfilerStorage.Pending)
                    return persistentBaseBytes + keywordBytes;
                long assetKeys = extra != null && extra.HasCustomEntries ? extra.Entries.Count : layout.KeyCount;
                long assetValBytes = extra != null && extra.HasCustomEntries ? extra.ValueBytes : layout.TotalBytes;
                return persistentBaseBytes + ProfilerInitialPropertyStateBytes
                    + assetKeys * ProfilerKeyBytes + assetValBytes + keywordBytes;
            }

            if (m_State.m_ProfilerStorage == ProfilerStorage.Pending)
                return initializedBaseBytes - ProfilerInitialPropertyStateBytes + keywordBytes + passBytes;

            long keys, keyCap, valBytes, valCap;
            if (extra != null && extra.HasCustomEntries)
            {
                keys = extra.Entries.Count;
                keyCap = extra.KeyCapacity;
                valBytes = extra.ValueBytes;
                valCap = extra.ValueCapacity;
            }
            else
            {
                keys = layout.KeyCount;
                keyCap = layout.KeyCount;
                valBytes = layout.TotalBytes;
                valCap = layout.TotalBytes;
            }
            return initializedBaseBytes
                + (keys + keyCap) * ProfilerKeyBytes
                + (valBytes + valCap)
                + keywordBytes
                + passBytes;
        }

        static int GrowDoubling(int capacity, int needed)
        {
            if (capacity >= needed) return capacity;
            int next = Math.Max(capacity, 1);
            while (next < needed) next *= 2;
            return next;
        }
    }
}
