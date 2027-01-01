using System;
using System.Buffers;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Experimental.Rendering;
using System.Runtime.InteropServices;
using System.Text;

namespace Unbound.Runtime
{
    internal static partial class FrameBuilder
    {
        const int MaxRetainedShadowSlotDraws = 32768;

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
        static bool SameString(string a, string b) =>
            ReferenceEquals(a, b) || string.Equals(a, b, StringComparison.Ordinal);

        static bool SameTags(string[] a, List<string> b)
        {
            int aLen = a?.Length ?? 0;
            int bLen = b?.Count ?? 0;
            if (aLen != bLen) return false;
            for (int i = 0; i < bLen; i++)
                if (!SameString(a[i], b[i])) return false;
            return true;
        }

        struct CachedDrawTableMaterial
        {
            internal Material Material;
            internal Material DrawnMaterial;
            internal int Version;
            internal int Queue;
            internal int PassCount;
            internal int ShaderId;
            internal int ExplicitPass;
            internal int ForwardAddPass;
            internal ulong VariantKey;
            internal ulong Handle;
            internal bool HasPass;
            internal bool HasDisabled;
            internal bool IsVertexLit;
            internal bool HasGrabPass;
            internal bool EnableInstancing;
            internal bool SupportsInstancing;
            internal bool HasEnabledMotionVectorsPass;
            internal uint TaggedBlockIdx;
        }

        struct CachedDrawTableMesh
        {
            internal Mesh Mesh;
            internal ulong Handle;
            internal int ContentVersion;
            internal int IndicesVersion;
            internal int SubMeshCount;
            internal int VertexCount;
            internal bool IsStaticBatched;
            internal bool Dirty;
        }

        internal static long s_NativeDrawTableRebuildCount;
        internal static long s_NativeDrawTableSlotInvalidations;

        const int MaxNativeDrawTables = 12;
        const uint ZeroDistKey = 0x80000000u;

        const uint StrMaskBase = 1u << 0;
        const uint StrMaskPerObjLights = 1u << 1;
        const uint StrMaskLightmaps = 1u << 2;
        const uint StrMaskProbes = 1u << 3;
        const uint StrMaskReflections = 1u << 4;
        const uint StrMaskBuiltinForward = 1u << 5;

        static void SyncNativeDrawStringIds(PerObjectData perObjectData, bool isBuiltinForward)
        {
            uint needed = StrMaskBase;
            if ((perObjectData & (PerObjectData.LightData | PerObjectData.LightIndices)) != 0) needed |= StrMaskPerObjLights;
            if ((perObjectData & PerObjectData.Lightmaps) != 0) needed |= StrMaskLightmaps | StrMaskProbes;
            if ((perObjectData & (PerObjectData.LightProbe | PerObjectData.OcclusionProbe)) != 0) needed |= StrMaskProbes;
            if ((perObjectData & (PerObjectData.ReflectionProbes | PerObjectData.ReflectionProbeData)) != 0) needed |= StrMaskReflections;
            if (isBuiltinForward) needed |= StrMaskBuiltinForward | StrMaskLightmaps | StrMaskProbes | StrMaskReflections;

            uint epoch = GfxStream.CurrentStreamEpoch;
            if (epoch == s_SyncedStringIdsEpoch && (s_SyncedStringIdsMask & needed) == needed)
            {
                SpeedTreeWindSystem.SyncNativeWindProfiles();
                return;
            }
            if (epoch != s_SyncedStringIdsEpoch)
            {
                s_NativeStringIds = default;
                s_SyncedStringIdsMask = 0;
                s_SyncedStringIdsEpoch = epoch;
            }
            uint missing = needed & ~s_SyncedStringIdsMask;
            if ((missing & StrMaskBase) != 0)
            {
                s_NativeStringIds.RenderingLayer = GfxStream.InternPropertyIdForNative(s_RenderingLayerId);
            }
            if ((missing & StrMaskPerObjLights) != 0)
            {
                s_NativeStringIds.LightData = GfxStream.InternPropertyIdForNative(s_LightDataId);
                s_NativeStringIds.LightIndices = GfxStream.InternPropertyIdForNative(s_LightIndicesId);
            }
            if ((missing & StrMaskLightmaps) != 0)
            {
                s_NativeStringIds.Lightmap = GfxStream.InternPropertyIdForNative(s_LightmapId);
                s_NativeStringIds.LightmapInd = GfxStream.InternPropertyIdForNative(s_LightmapIndId);
                s_NativeStringIds.ShadowMask = GfxStream.InternPropertyIdForNative(s_ShadowMaskId);
                s_NativeStringIds.LightmapST = GfxStream.InternPropertyIdForNative(s_LightmapSTId);
                s_NativeStringIds.LightmapHDR = GfxStream.InternPropertyIdForNative(s_LightmapHDRId);
                var kwNames = BakedLighting.DrawKeywordNames;
                for (int k = 0; k < BakedLighting.DrawKeywordCount; k++)
                    s_NativeStringIds.KwIds[k] = GfxStream.InternStringForNative(kwNames[k]);
            }
            if ((missing & StrMaskProbes) != 0)
            {
                s_NativeStringIds.SH[0] = GfxStream.InternPropertyIdForNative(s_SHArId);
                s_NativeStringIds.SH[1] = GfxStream.InternPropertyIdForNative(s_SHAgId);
                s_NativeStringIds.SH[2] = GfxStream.InternPropertyIdForNative(s_SHAbId);
                s_NativeStringIds.SH[3] = GfxStream.InternPropertyIdForNative(s_SHBrId);
                s_NativeStringIds.SH[4] = GfxStream.InternPropertyIdForNative(s_SHBgId);
                s_NativeStringIds.SH[5] = GfxStream.InternPropertyIdForNative(s_SHBbId);
                s_NativeStringIds.SH[6] = GfxStream.InternPropertyIdForNative(s_SHCId);
                s_NativeStringIds.ProbesOcclusion = GfxStream.InternPropertyIdForNative(s_ProbesOcclusionId);
            }
            if ((missing & StrMaskReflections) != 0)
            {
                s_NativeStringIds.SpecCube0 = GfxStream.InternPropertyIdForNative(s_SpecCube0Id);
                s_NativeStringIds.SpecCube1 = GfxStream.InternPropertyIdForNative(s_SpecCube1Id);
                s_NativeStringIds.SpecHdr0 = GfxStream.InternPropertyIdForNative(s_SpecHdr0Id);
                s_NativeStringIds.SpecHdr1 = GfxStream.InternPropertyIdForNative(s_SpecHdr1Id);
                s_NativeStringIds.SpecMin0 = GfxStream.InternPropertyIdForNative(s_SpecMin0Id);
                s_NativeStringIds.SpecMin1 = GfxStream.InternPropertyIdForNative(s_SpecMin1Id);
                s_NativeStringIds.SpecMax0 = GfxStream.InternPropertyIdForNative(s_SpecMax0Id);
                s_NativeStringIds.SpecMax1 = GfxStream.InternPropertyIdForNative(s_SpecMax1Id);
                s_NativeStringIds.SpecPos0 = GfxStream.InternPropertyIdForNative(s_SpecPos0Id);
                s_NativeStringIds.SpecPos1 = GfxStream.InternPropertyIdForNative(s_SpecPos1Id);
            }
            if ((missing & StrMaskBuiltinForward) != 0)
            {
                s_NativeStringIds.KwIds[7] = GfxStream.InternStringForNative("SHADOWS_SCREEN");
                s_NativeStringIds.KwIds[8] = GfxStream.InternStringForNative("VERTEXLIGHT_ON");
                s_NativeStringIds.WorldSpaceLightPos0 = GfxStream.InternPropertyIdForNative(s_WorldSpaceLightPos0Id);
                s_NativeStringIds.LightColor0 = GfxStream.InternPropertyIdForNative(s_LightColor0Id);
                s_NativeStringIds.WorldToLight = GfxStream.InternPropertyIdForNative(s_WorldToLightId);
                s_NativeStringIds.LightTexture0 = GfxStream.InternPropertyIdForNative(s_LightTexture0Id);
                s_NativeStringIds.LightTextureB0 = GfxStream.InternPropertyIdForNative(s_LightTextureB0Id);
                s_NativeStringIds.OcclusionMaskSelector = GfxStream.InternPropertyIdForNative(s_OcclusionMaskSelectorId);
                s_NativeStringIds.FourLightPosX0 = GfxStream.InternPropertyIdForNative(s_4LightPosX0Id);
                s_NativeStringIds.FourLightPosY0 = GfxStream.InternPropertyIdForNative(s_4LightPosY0Id);
                s_NativeStringIds.FourLightPosZ0 = GfxStream.InternPropertyIdForNative(s_4LightPosZ0Id);
                s_NativeStringIds.FourLightAtten0 = GfxStream.InternPropertyIdForNative(s_4LightAtten0Id);
                s_NativeStringIds.UnityLightColor = GfxStream.InternPropertyIdForNative(s_UnityLightColorId);
                var addKws = ForwardLights.AddKeywords;
                for (int k = 0; k < addKws.Length && k < 5; k++)
                    s_NativeStringIds.KwAddLight[k] = GfxStream.InternStringForNative(addKws[k]);
            }
            // Note: interning may have rolled `CurrentStreamEpoch` if stream buffer synced.
            s_SyncedStringIdsEpoch = GfxStream.CurrentStreamEpoch;
            s_SyncedStringIdsMask |= missing;
            RenderWorldNative.DrawTableSetStringIds(in s_NativeStringIds);
            SpeedTreeWindSystem.SyncNativeWindProfiles();
        }

        static unsafe void EnsureNativeSortingGroupsSynced()
        {
            bool anyLive = SortingGroup.HasAnyLive;
            int version = SortingGroup.s_StateVersion;
            int layoutEpoch = RenderRegistry.Renderers.SlotLayoutEpoch;
            int rendererGen = RenderRegistry.Renderers.Generation;
            if (!anyLive)
            {
                if (s_SyncedSortingGroupCount != 0)
                {
                    s_SyncedSortingGroupCount = 0;
                    s_SyncedSortingGroupHasRect = false;
                    s_SyncedSortingGroupVersion = version;
                    s_SyncedSortingGroupLayoutEpoch = layoutEpoch;
                    s_SyncedSortingGroupRendererGen = rendererGen;
                    RenderWorldNative.SyncSortingGroups(ReadOnlySpan<NativeSortingGroupDesc>.Empty, ReadOnlySpan<int>.Empty);
                }
                return;
            }
            if (!s_SyncedSortingGroupHasRect
                && version == s_SyncedSortingGroupVersion
                && layoutEpoch == s_SyncedSortingGroupLayoutEpoch
                && rendererGen == s_SyncedSortingGroupRendererGen)
                return;

            var active = SortingGroup.ActiveGroups;
            int groupCount = active.Count;
            if (s_NativeSortingGroupScratch.Length < groupCount)
                s_NativeSortingGroupScratch = new NativeSortingGroupDesc[Math.Max(groupCount, s_NativeSortingGroupScratch.Length * 2)];
            s_SortingGroupSlotMap.Clear();
            for (int i = 0; i < groupCount; i++)
                s_SortingGroupSlotMap[active[i]] = i;

            bool anyRect = false;
            for (int i = 0; i < groupCount; i++)
            {
                var g = active[i];
                var t = g.m_GameObject?.m_Transform;
                TransformHierarchyHeader* hdr = null;
                uint tslot = 0;
                Vector3 fallbackPos = default;
                if (t != null)
                {
                    if (!t.TryGetNativeTransformHandle(out hdr, out tslot, out _)
                        || (hdr->Flags & TransformHierarchyHeader.HierarchyFlagHasRect) != 0)
                    {
                        hdr = null;
                        fallbackPos = t.position;
                        anyRect = true;
                    }
                }
                int parentSlot = -1;
                if (!g.m_SortAtRoot && t != null && t.m_Parent != null)
                {
                    var parentGroup = SortingGroup.NearestFrom(t.m_Parent);
                    if (parentGroup != null && s_SortingGroupSlotMap.TryGetValue(parentGroup, out int pIdx))
                        parentSlot = pIdx;
                }
                s_NativeSortingGroupScratch[i] = new NativeSortingGroupDesc
                {
                    TransformHeader = hdr,
                    InstanceId = g.GetInstanceID(),
                    SortingLayerId = g.m_SortingLayerID,
                    SortingLayerValue = SortingLayer.GetLayerValueFromID(g.m_SortingLayerID),
                    SortingOrder = g.m_SortingOrder,
                    ParentGroupSlot = parentSlot,
                    TransformSlot = tslot,
                    FallbackPos = fallbackPos,
                    SortAtRoot = g.m_SortAtRoot ? (byte)1 : (byte)0,
                    Enabled = g.isActiveAndEnabled ? (byte)1 : (byte)0,
                };
            }

            int rCount = RenderRegistry.Renderers.SlotCapacity;
            if (s_RendererGroupSlotScratch.Length < rCount)
                s_RendererGroupSlotScratch = new int[Math.Max(rCount, s_RendererGroupSlotScratch.Length * 2)];
            for (int s = 0; s < rCount; s++)
            {
                var r = RenderRegistry.Renderers.SlotAt(s);
                if (r is null || r.m_Destroyed)
                {
                    s_RendererGroupSlotScratch[s] = -1;
                    continue;
                }
                var enc = SortingGroup.Enclosing(r);
                s_RendererGroupSlotScratch[s] = (enc != null && s_SortingGroupSlotMap.TryGetValue(enc, out int gs)) ? gs : -1;
            }
            s_SortingGroupSlotMap.Clear();

            RenderWorldNative.SyncSortingGroups(
                s_NativeSortingGroupScratch.AsSpan(0, groupCount),
                s_RendererGroupSlotScratch.AsSpan(0, rCount));
            s_SyncedSortingGroupCount = groupCount;
            s_SyncedSortingGroupHasRect = anyRect;
            s_SyncedSortingGroupVersion = version;
            s_SyncedSortingGroupLayoutEpoch = layoutEpoch;
            s_SyncedSortingGroupRendererGen = rendererGen;
        }

        static void SyncNativePerObjectLights(CullingData data, int mainLight, bool lightmaps)
        {
            bool measuredIndices = Compat.CullingIndexListsMeasured;
            int resolvedMain = Culling.ResolveMainLightIndex(data, mainLight);
            Light mainLightObj = resolvedMain >= 0 ? data.Lights[resolvedMain].light : null;
            int mainCullingMask = mainLightObj != null ? mainLightObj.cullingMask : 0;
            bool mainInLightmap = mainLightObj != null && InLightmap(mainLightObj);

            var prepared = Culling.EnsurePreparedLights(data, out bool hasSubtractive);
            int lightCount = 0;
            if (prepared.Length > 0)
            {
                if (s_NativeDrawLightsScratch.Length < prepared.Length)
                    s_NativeDrawLightsScratch = new NativePreparedLight[Math.Max(prepared.Length, s_NativeDrawLightsScratch.Length * 2)];
                for (int i = 0; i < prepared.Length; i++)
                {
                    ref readonly var p = ref prepared[i];
                    int mapped = data.MapLightIndex(p.Index);
                    if (mapped < 0) continue;
                    var nl = new NativePreparedLight
                    {
                        MappedIndex = mapped,
                        LightType = (int)p.Type,
                        CullingMask = p.CullingMask,
                        InLightmap = p.InLightmap ? 1u : 0u,
                        Position = p.Position,
                        RangeSq = p.RangeSq,
                        FalloffFactor = p.FalloffFactor,
                        Brightness = p.Brightness,
                        DirectionalImportance = p.DirectionalImportance,
                        RenderModeBias = p.RenderModeBiasValue,
                    };
                    if (p.Type == LightType.Spot)
                    {
                        nl.PlaneN[0] = p.P0N; nl.PlaneAbsN[0] = p.P0A; nl.PlaneD[0] = p.P0D;
                        nl.PlaneN[1] = p.P1N; nl.PlaneAbsN[1] = p.P1A; nl.PlaneD[1] = p.P1D;
                        nl.PlaneN[2] = p.P2N; nl.PlaneAbsN[2] = p.P2A; nl.PlaneD[2] = p.P2D;
                        nl.PlaneN[3] = p.P3N; nl.PlaneAbsN[3] = p.P3A; nl.PlaneD[3] = p.P3D;
                        nl.PlaneN[4] = p.P4N; nl.PlaneAbsN[4] = p.P4A; nl.PlaneD[4] = p.P4D;
                        nl.PlaneN[5] = p.P5N; nl.PlaneAbsN[5] = p.P5A; nl.PlaneD[5] = p.P5D;
                    }
                    s_NativeDrawLightsScratch[lightCount++] = nl;
                }
            }

            if (measuredIndices)
                Culling.EnsureLightIndices(data);
            if (measuredIndices && data.LightIndicesBuilt)
            {
                int rCount = RenderRegistry.Renderers.SlotCapacity;
                if (s_NativeDrawSlotRangesScratch.Length < rCount)
                    s_NativeDrawSlotRangesScratch = new NativeObjectIndexRange[Math.Max(rCount, s_NativeDrawSlotRangesScratch.Length * 2)];
                for (int s = 0; s < rCount; s++)
                {
                    var r = RenderRegistry.Renderers.SlotAt(s);
                    if (r != null && data.RendererLightRanges.TryGetValue(r, out var rg))
                        s_NativeDrawSlotRangesScratch[s] = new NativeObjectIndexRange { Offset = (uint)rg.Offset, Count = (uint)rg.Count };
                    else
                        s_NativeDrawSlotRangesScratch[s] = default;
                }
                RenderWorldNative.DrawTableSetPerObjectLights(
                    enabled: true,
                    lightmapsEnabled: lightmaps,
                    hasSubtractiveLight: data.HasSubtractiveLight,
                    mainLightCullingMask: mainCullingMask,
                    mainLightInLightmap: mainInLightmap,
                    lights: s_NativeDrawLightsScratch.AsSpan(0, lightCount),
                    cullingIndices: CollectionsMarshal.AsSpan(data.LightIndices),
                    cullingInLightmap: CollectionsMarshal.AsSpan(data.LightInLightmap),
                    slotRanges: s_NativeDrawSlotRangesScratch.AsSpan(0, rCount));
                return;
            }

            RenderWorldNative.DrawTableSetPerObjectLights(
                enabled: true,
                lightmapsEnabled: lightmaps,
                hasSubtractiveLight: hasSubtractive,
                mainLightCullingMask: mainCullingMask,
                mainLightInLightmap: mainInLightmap,
                lights: s_NativeDrawLightsScratch.AsSpan(0, lightCount),
                cullingIndices: ReadOnlySpan<int>.Empty,
                cullingInLightmap: ReadOnlySpan<byte>.Empty,
                slotRanges: ReadOnlySpan<NativeObjectIndexRange>.Empty);
        }

        struct CachedFallbackDrawTableMaterial
        {
            internal Material Material;
            internal int Version;
            internal int Queue;
            internal bool HasPass;
        }

        struct CachedSkinnedSlot
        {
            internal int Slot;
            internal SkinnedMeshRenderer Renderer;
            internal Mesh SourceMesh;
            internal int SourceContentVersion;
            internal Mesh SkinnedMesh;
            internal ulong MeshHandle;
            internal int SubMeshCount;
            internal int IndicesVersion;
            internal int VertexCount;
            internal Transform SkinRoot;
            internal bool UnscaledModel;
            internal bool IsSkip;
        }

        sealed class NativeDrawTableState
        {
            internal readonly uint TableId;
            internal uint Stamp = 1;
            internal bool Populated;
            internal bool IsShadows;
            internal byte PassMode;
            internal int EntryCount;
            internal CachedDrawTableMaterial[] Materials = new CachedDrawTableMaterial[64];
            internal int MaterialCount;
            internal readonly Dictionary<Material, uint> MaterialMap = new Dictionary<Material, uint>(ReferenceEqualityComparer.Instance);
            internal CachedFallbackDrawTableMaterial[] FallbackMaterials = Array.Empty<CachedFallbackDrawTableMaterial>();
            internal int FallbackMaterialCount;
            internal readonly Dictionary<Material, int> FallbackMaterialMap = new Dictionary<Material, int>(ReferenceEqualityComparer.Instance);
            internal CachedDrawTableMesh[] Meshes = new CachedDrawTableMesh[64];
            internal int MeshCount;
            internal int[] FreeMeshIndices = Array.Empty<int>();
            internal int FreeMeshIndexCount;
            internal readonly Dictionary<Mesh, int> MeshMap = new Dictionary<Mesh, int>(ReferenceEqualityComparer.Instance);
            internal int[] SlotMeshIndex = Array.Empty<int>();
            internal int[] SlotTrackedPos = Array.Empty<int>();
            internal int[] TrackedMeshSlots = Array.Empty<int>();
            internal int TrackedMeshSlotCount;
            internal int LodEpoch = -1;
            internal int PassGen = -1;
            internal int MeshVersion = -1;
            internal int SlotLayoutEpoch = -1;
            internal int TexDestroyed = -1;
            internal int WindEpoch = -1;
            internal int LastAnyMatVersion = -1;
            internal int LastTexSync = -1;
            internal int LightmapVersion = -1;
            internal int ProbeSetVersion = -1;
            internal long ReflectionVersion = -1;
            internal LightProbeOutsideHullStrategy OutsideHullStrategy;
            internal int LppvCount = -1;
            internal uint LightingProfileMask;
            internal string Pipeline;
            internal string[] Tags;
            internal bool UseSortLayer;
            internal bool ExcludeMotion;
            internal bool AnyTextMesh;
            internal float ScaleW = -1f;
            internal float ScaleH = -1f;
            internal int SkinPass = -1;
            internal readonly List<CachedSkinnedSlot> SkinnedSlots = new List<CachedSkinnedSlot>(16);
            internal bool HasTagged;
            internal bool TaggedPassTag;
            internal string TaggedTagName;
            internal string[] TaggedValues = Array.Empty<string>();
            internal RenderStateBlock[] TaggedBlocks = Array.Empty<RenderStateBlock>();
            internal int TaggedCount;
            internal long LastUseTick;

            internal NativeDrawTableState(uint tableId) { TableId = tableId; }

            internal void RecordSkinnedSlot(in CachedSkinnedSlot entry)
            {
                var recorded = entry;
                if (recorded.SourceMesh is not null)
                {
                    recorded.SourceMesh.m_UsedByMeshFilter = true;
                    recorded.SourceContentVersion = recorded.SourceMesh.m_ContentVersion;
                }
                var span = CollectionsMarshal.AsSpan(SkinnedSlots);
                for (int i = 0; i < span.Length; i++)
                {
                    if (span[i].Slot == recorded.Slot)
                    {
                        span[i] = recorded;
                        return;
                    }
                }
                SkinnedSlots.Add(recorded);
            }

            internal void RemoveSkinnedSlot(int slot)
            {
                for (int i = SkinnedSlots.Count - 1; i >= 0; i--)
                {
                    if (SkinnedSlots[i].Slot == slot)
                    {
                        int last = SkinnedSlots.Count - 1;
                        if (i != last) SkinnedSlots[i] = SkinnedSlots[last];
                        SkinnedSlots.RemoveAt(last);
                        return;
                    }
                }
            }

            internal bool SameTagged(RendererLists.TaggedStates tagged)
            {
                if (tagged == null) return !HasTagged;
                if (!HasTagged || TaggedPassTag != tagged.PassTag || !SameString(TaggedTagName, tagged.TagName) || TaggedCount != tagged.Count)
                    return false;
                for (int i = 0; i < TaggedCount; i++)
                {
                    if (!SameString(TaggedValues[i], tagged.ValueAt(i)) || !TaggedBlocks[i].Equals(tagged.BlockAt(i)))
                        return false;
                }
                return true;
            }

            internal void CopyTaggedFrom(RendererLists.TaggedStates tagged)
            {
                if (tagged == null)
                {
                    HasTagged = false;
                    TaggedPassTag = false;
                    TaggedTagName = null;
                    TaggedCount = 0;
                    RenderWorldNative.DrawTableSetTaggedBlocks(TableId, ReadOnlySpan<NativeStateOverride>.Empty);
                    return;
                }
                HasTagged = true;
                TaggedPassTag = tagged.PassTag;
                TaggedTagName = tagged.TagName;
                int count = tagged.Count;
                TaggedCount = count;
                if (TaggedValues.Length < count)
                {
                    TaggedValues = new string[count];
                    TaggedBlocks = new RenderStateBlock[count];
                }
                NativeStateOverride[] heapBuf = count > 16 ? new NativeStateOverride[count] : null;
                Span<NativeStateOverride> nativeBlocks = heapBuf != null ? heapBuf.AsSpan() : stackalloc NativeStateOverride[count];
                for (int i = 0; i < count; i++)
                {
                    TaggedValues[i] = tagged.ValueAt(i);
                    var b = tagged.BlockAt(i);
                    TaggedBlocks[i] = b;
                    nativeBlocks[i] = NativeStateOverride.From(in b);
                }
                RenderWorldNative.DrawTableSetTaggedBlocks(TableId, nativeBlocks);
            }

            internal void RecordMeshSlot(int slot, int meshIdx)
            {
                if (slot < 0) return;
                if (SlotMeshIndex.Length <= slot)
                {
                    int oldLen = SlotMeshIndex.Length;
                    int newLen = Math.Max(slot + 1, Math.Max(64, oldLen * 2));
                    Array.Resize(ref SlotMeshIndex, newLen);
                    Array.Fill(SlotMeshIndex, -1, oldLen, newLen - oldLen);
                    Array.Resize(ref SlotTrackedPos, newLen);
                    Array.Fill(SlotTrackedPos, -1, oldLen, newLen - oldLen);
                }
                if (SlotTrackedPos[slot] < 0)
                {
                    if (TrackedMeshSlotCount == TrackedMeshSlots.Length)
                        Array.Resize(ref TrackedMeshSlots, Math.Max(64, TrackedMeshSlots.Length * 2));
                    SlotTrackedPos[slot] = TrackedMeshSlotCount;
                    TrackedMeshSlots[TrackedMeshSlotCount++] = slot;
                }
                SlotMeshIndex[slot] = meshIdx;
            }

            internal void ClearMeshSlot(int slot)
            {
                if ((uint)slot >= (uint)SlotMeshIndex.Length) return;
                SlotMeshIndex[slot] = -1;
                int pos = SlotTrackedPos[slot];
                if (pos >= 0)
                {
                    int lastIdx = --TrackedMeshSlotCount;
                    if (pos != lastIdx)
                    {
                        int movedSlot = TrackedMeshSlots[lastIdx];
                        TrackedMeshSlots[pos] = movedSlot;
                        SlotTrackedPos[movedSlot] = pos;
                    }
                    SlotTrackedPos[slot] = -1;
                }
            }

            internal void ClearTrackedMeshes()
            {
                if (MeshCount > 0)
                {
                    Array.Clear(Meshes, 0, MeshCount);
                    MeshCount = 0;
                }
                FreeMeshIndexCount = 0;
                MeshMap.Clear();
                for (int i = 0; i < TrackedMeshSlotCount; i++)
                {
                    int s = TrackedMeshSlots[i];
                    if ((uint)s < (uint)SlotMeshIndex.Length)
                    {
                        SlotMeshIndex[s] = -1;
                        SlotTrackedPos[s] = -1;
                    }
                }
                TrackedMeshSlotCount = 0;
            }

            internal void Clear()
            {
                if (MaterialCount > 0)
                {
                    Array.Clear(Materials, 0, MaterialCount);
                    MaterialCount = 0;
                }
                MaterialMap.Clear();
                if (FallbackMaterialCount > 0)
                {
                    Array.Clear(FallbackMaterials, 0, FallbackMaterialCount);
                    FallbackMaterialCount = 0;
                }
                FallbackMaterialMap.Clear();
                ClearTrackedMeshes();
                EntryCount = 0;
                Populated = false;
                Stamp++;
                if (Stamp == 0) Stamp = 1;
                LodEpoch = -1;
                MeshVersion = -1;
                SlotLayoutEpoch = -1;
                TexDestroyed = -1;
                WindEpoch = -1;
                LastAnyMatVersion = -1;
                LastTexSync = -1;
                LightmapVersion = -1;
                ProbeSetVersion = -1;
                ReflectionVersion = -1;
                LppvCount = -1;
                LightingProfileMask = 0;
                SkinPass = -1;
                SkinnedSlots.Clear();
                HasTagged = false;
                TaggedPassTag = false;
                TaggedTagName = null;
                TaggedCount = 0;
                Tags = null;
                RenderWorldNative.DrawTableReset(TableId, 0);
            }
        }

        static NativeDrawTableState[] CreateNativeDrawTables()
        {
            var tables = new NativeDrawTableState[MaxNativeDrawTables];
            for (int i = 0; i < MaxNativeDrawTables; i++)
                tables[i] = new NativeDrawTableState((uint)i);
            return tables;
        }

        static NativeDrawTableState AcquireNativeDrawTable(bool isShadows, byte passMode, bool useSortLayer, uint lightingProfileMask, List<string> passTags, RendererLists.TaggedStates tagged = null, bool excludeMotion = false)
        {
            long tick = ++s_NativeDrawTableUseTick;
            if (isShadows)
            {
                var t = s_NativeDrawTables[0];
                t.LastUseTick = tick;
                return t;
            }
            int emptyIdx = -1;
            int lruIdx = 1;
            long lruTick = long.MaxValue;
            for (int i = 1; i < MaxNativeDrawTables; i++)
            {
                var t = s_NativeDrawTables[i];
                if (t.Tags != null && !t.IsShadows && t.PassMode == passMode && t.UseSortLayer == useSortLayer
                    && t.ExcludeMotion == excludeMotion
                    && t.LightingProfileMask == lightingProfileMask && SameTags(t.Tags, passTags)
                    && t.SameTagged(tagged))
                {
                    t.LastUseTick = tick;
                    return t;
                }
                if (t.Tags == null)
                {
                    if (emptyIdx < 0) emptyIdx = i;
                }
                else if (t.LastUseTick < lruTick)
                {
                    lruTick = t.LastUseTick;
                    lruIdx = i;
                }
            }
            var chosen = s_NativeDrawTables[emptyIdx >= 0 ? emptyIdx : lruIdx];
            chosen.LastUseTick = tick;
            return chosen;
        }

        /// <summary>Releases all cached native draw-table references immediately (called on domain reload,
        /// asset unload, or when a cached renderer/material/mesh was mutated or destroyed).</summary>
        internal static void ClearShadowSlotCache()
        {
            if (s_ShadowSlotCacheDepth != 0) return;
            ClearNativeDrawTableCache();
        }

        static void ClearNativeDrawTableCache()
        {
            ClearTraceMeshCache();
            for (int i = 0; i < MaxNativeDrawTables; i++)
                s_NativeDrawTables[i].Clear();
            s_SyncedSortingGroupVersion = -1;
            s_SyncedSortingGroupLayoutEpoch = -1;
            s_SyncedSortingGroupRendererGen = -1;
            s_SyncedSortingGroupCount = 0;
            s_SyncedSortingGroupHasRect = false;
            s_SyncedStringIdsEpoch = 0;
            s_SyncedStringIdsMask = 0;
        }

        /// <summary>End-of-frame hook: keeps valid static draw-table entries across frames, while
        /// immediately dropping references whenever any renderer, material, mesh, or texture was
        /// edited or destroyed so unloaded assets are never retained past the frame.</summary>
        internal static void EndFrameShadowSlotCache()
        {
            if (s_ShadowSlotCacheDepth != 0) return;
            int slotLayoutEpoch = RenderRegistry.Renderers.SlotLayoutEpoch;
            for (int ti = 0; ti < MaxNativeDrawTables; ti++)
            {
                var table = s_NativeDrawTables[ti];
                if (!table.Populated) continue;
                bool drop = table.SlotLayoutEpoch != slotLayoutEpoch
                    || table.TexDestroyed != Texture.s_DestroyedEpoch
                    || table.WindEpoch != SpeedTreeWindSystem.TreeRegistryEpoch
                    || table.EntryCount > MaxRetainedShadowSlotDraws;
                if (!drop)
                {
                    for (int i = 0; i < table.MaterialCount; i++)
                    {
                        var m = table.Materials[i].Material;
                        var dm = table.Materials[i].DrawnMaterial;
                        if (m is null || m.m_Destroyed || (dm is not null && dm.m_Destroyed)) { drop = true; break; }
                    }
                }
                if (!drop)
                {
                    for (int i = 0; i < table.FallbackMaterialCount; i++)
                    {
                        var m = table.FallbackMaterials[i].Material;
                        if (m is null || m.m_Destroyed) { drop = true; break; }
                    }
                }
                if (!drop && table.SkinnedSlots.Count > 0)
                {
                    var skinned = CollectionsMarshal.AsSpan(table.SkinnedSlots);
                    for (int i = 0; i < skinned.Length; i++)
                    {
                        ref readonly var s = ref skinned[i];
                        if (s.Renderer is null || s.Renderer.m_Destroyed
                            || (s.SourceMesh is not null && s.SourceMesh.m_Destroyed)
                            || (s.SkinnedMesh is not null && s.SkinnedMesh.m_Destroyed)
                            || (s.SkinRoot is not null && s.SkinRoot.m_Destroyed))
                        {
                            drop = true;
                            break;
                        }
                    }
                }
                if (drop)
                {
                    table.Clear();
                }
                else
                {
                    // Prune destroyed Mesh references unconditionally (Object.DestroyImmediate on a
                    // Mesh does not increment Mesh.s_AnyVersion) and recycle their Mesh table slots
                    // so destroyed procedural meshes are neither retained nor leak table capacity.
                    PruneDestroyedTableMeshes(table);
                }
            }
        }

        static unsafe void InvalidateDirtyMeshSlots(NativeDrawTableState table)
        {
            long seq = s_Sequence;
            int write = 0;
            for (int ti = 0; ti < table.TrackedMeshSlotCount; ti++)
            {
                int slot = table.TrackedMeshSlots[ti];
                if ((uint)slot >= (uint)table.SlotMeshIndex.Length) continue;
                int mIdx = table.SlotMeshIndex[slot];
                if (mIdx < 0)
                {
                    table.SlotTrackedPos[slot] = -1;
                    continue;
                }
                if (table.Meshes[mIdx].Dirty)
                {
                    RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)slot, 0u,
                        RenderWorldNative.DrawSlotUncached, null, 0, 0,
                        ReadOnlySpan<NativeDrawEntry>.Empty, false, 0, 0, false, ZeroDistKey, ref seq);
                    table.SlotMeshIndex[slot] = -1;
                    table.SlotTrackedPos[slot] = -1;
                    s_NativeDrawTableSlotInvalidations++;
                }
                else
                {
                    table.SlotTrackedPos[slot] = write;
                    table.TrackedMeshSlots[write++] = slot;
                }
            }
            table.TrackedMeshSlotCount = write;
        }

        static unsafe void PruneDestroyedTableMeshes(NativeDrawTableState table)
        {
            bool anyDestroyed = false;
            for (int i = 0; i < table.MeshCount; i++)
            {
                ref var cm = ref table.Meshes[i];
                var m = cm.Mesh;
                if (m is not null && m.m_Destroyed)
                {
                    cm.Dirty = true;
                    anyDestroyed = true;
                    table.MeshMap.Remove(m);
                    cm.Mesh = null;
                    if (table.FreeMeshIndexCount == table.FreeMeshIndices.Length)
                        Array.Resize(ref table.FreeMeshIndices, Math.Max(32, table.FreeMeshIndices.Length * 2));
                    table.FreeMeshIndices[table.FreeMeshIndexCount++] = i;
                }
            }
            if (!anyDestroyed) return;
            InvalidateDirtyMeshSlots(table);
            for (int i = 0; i < table.MeshCount; i++)
                table.Meshes[i].Dirty = false;
        }

        static unsafe uint BeginNativeDrawTablePass(NativeDrawTableState table, bool isShadows, byte passMode, bool useSortLayer, uint lightingProfileMask, bool anyTextMesh, List<string> passTags, RendererLists.TaggedStates tagged = null, bool excludeMotion = false)
        {
            int lodEpoch = Shader.s_LodEpoch;
            int passGen = ShaderPassInfo.s_Generation;
            int meshVersion = Mesh.s_AnyVersion;
            int slotLayoutEpoch = RenderRegistry.Renderers.SlotLayoutEpoch;
            int texDestroyed = Texture.s_DestroyedEpoch;
            int windEpoch = SpeedTreeWindSystem.TreeRegistryEpoch;
            int lmVersion = LightmapSettings.s_Version;
            int probeVersion = LightProbes.CurrentRenderSet.Version;
            long reflVersion = ReflectionProbe.SnapshotVersion;
            var outsideHull = GraphicsSettings.lightProbeOutsideHullStrategy;
            int lppvCount = LightProbeProxyVolume.s_StateVersion;
            string pipeline = Shader.s_GlobalRenderPipeline;
            float scaleW = ScalableBufferManager.widthScaleFactor;
            float scaleH = ScalableBufferManager.heightScaleFactor;

            bool reusable = lodEpoch == table.LodEpoch
                && passGen == table.PassGen
                && slotLayoutEpoch == table.SlotLayoutEpoch
                && texDestroyed == table.TexDestroyed
                && windEpoch == table.WindEpoch
                && table.IsShadows == isShadows
                && table.PassMode == passMode
                && table.LightingProfileMask == lightingProfileMask
                && (lightingProfileMask == 0 || (lmVersion == table.LightmapVersion && probeVersion == table.ProbeSetVersion && reflVersion == table.ReflectionVersion && outsideHull == table.OutsideHullStrategy && lppvCount == table.LppvCount))
                && SameString(pipeline, table.Pipeline)
                && SameTags(table.Tags, passTags)
                && table.SameTagged(tagged)
                && useSortLayer == table.UseSortLayer
                && excludeMotion == table.ExcludeMotion
                && anyTextMesh == table.AnyTextMesh
                && scaleW == table.ScaleW
                && scaleH == table.ScaleH
                && table.EntryCount <= MaxRetainedShadowSlotDraws;

            int anyMatVersion = Material.s_AnyVersion;
            int texSync = Texture.s_SyncEpoch;
            if (reusable && (anyMatVersion != table.LastAnyMatVersion || texSync != table.LastTexSync))
            {
                bool texSyncChanged = texSync != table.LastTexSync;
                for (int i = 0; i < table.MaterialCount; i++)
                {
                    ref var cm = ref table.Materials[i];
                    var mat = cm.Material;
                    var prevDrawn = cm.DrawnMaterial;
                    if (mat == null || mat.m_Destroyed || (prevDrawn != null && prevDrawn.m_Destroyed)) { reusable = false; break; }
                    mat.Inherit();
                    if (mat.m_Version != cm.Version || texSyncChanged || (prevDrawn != null && prevDrawn.m_Dirty))
                    {
                        if (passMode == RenderWorldNative.PassModeBuiltinForward)
                        {
                            int q = mat.QueueForDraw();
                            bool hd = mat.HasDisabledPasses;
                            var sh = mat.shader;
                            bool hp = sh == null || !sh.IsLodHidden;
                            var passInfo = sh?.PassInfo;
                            int pc = passInfo is { Found: true } ? passInfo.ForwardPasses.Count : 1;
                            bool hasGrab = passInfo is { HasGrabPass: true };
                            int sid = sh != null ? sh.GetInstanceID() : 0;
                            int addPass = mat.PassDisabled("ForwardAdd") ? -1 : ForwardAddPass(sh);
                            bool isVl = ClassifyVertexLit(sh) != VertexLitKind.None;
                            if (hp != cm.HasPass || hd != cm.HasDisabled || q != cm.Queue || pc != cm.PassCount
                                || sid != cm.ShaderId || addPass != cm.ForwardAddPass || isVl != cm.IsVertexLit
                                || hasGrab != cm.HasGrabPass)
                            {
                                reusable = false;
                                break;
                            }
                            if (hp && !hd)
                            {
                                ulong newHandle = mat.SyncFast();
                                if (newHandle != cm.Handle)
                                {
                                    cm.Handle = newHandle;
                                    RenderWorldNative.DrawTableUpdateMaterialHandle(table.TableId, (uint)i, newHandle);
                                }
                            }
                        }
                        else if (passMode == RenderWorldNative.PassModeExplicit)
                        {
                            ulong srcHandle = mat.SyncFast();
                            int q = mat.QueueForDraw();
                            bool hp = ShadowCaster(mat, out var drawnMat, out int explicitPass);
                            int sid = hp && drawnMat?.shader != null ? drawnMat.shader.GetInstanceID() : 0;
                            if (hp != cm.HasPass || q != cm.Queue || explicitPass != cm.ExplicitPass
                                || sid != cm.ShaderId || !ReferenceEquals(drawnMat, cm.DrawnMaterial))
                            {
                                reusable = false;
                                break;
                            }
                            if (hp)
                            {
                                ulong newHandle = ReferenceEquals(drawnMat, mat) ? srcHandle : drawnMat.SyncFast();
                                if (newHandle != cm.Handle)
                                {
                                    cm.Handle = newHandle;
                                    RenderWorldNative.DrawTableUpdateMaterialHandle(table.TableId, (uint)i, newHandle);
                                }
                            }
                        }
                        else
                        {
                            mat.GetTagListDrawInfo(passTags, out int q, out int firstPass, out int pc, out ulong vk, out int sid, out bool hd, out bool hp);
                            bool enInst = mat.enableInstancing;
                            uint taggedIdx = 0u;
                            if (tagged != null && hp && !hd)
                            {
                                int bi = tagged.IndexFor(mat, firstPass);
                                if (tagged.Block(bi).HasValue) taggedIdx = (uint)(bi + 1);
                            }
                            if (hp != cm.HasPass || hd != cm.HasDisabled || q != cm.Queue || pc != cm.PassCount
                                || vk != cm.VariantKey || sid != cm.ShaderId || enInst != cm.EnableInstancing
                                || taggedIdx != cm.TaggedBlockIdx
                                || (excludeMotion && HasEnabledMotionVectorsPass(mat) != cm.HasEnabledMotionVectorsPass))
                            {
                                reusable = false;
                                break;
                            }
                            if (hp && !hd)
                            {
                                ulong newHandle = mat.SyncFast();
                                if (newHandle != cm.Handle)
                                {
                                    cm.Handle = newHandle;
                                    RenderWorldNative.DrawTableUpdateMaterialHandle(table.TableId, (uint)i, newHandle);
                                }
                            }
                        }
                        cm.Version = mat.m_Version;
                    }
                }
                if (reusable)
                {
                    for (int i = 0; i < table.FallbackMaterialCount; i++)
                    {
                        ref var fm = ref table.FallbackMaterials[i];
                        var mat = fm.Material;
                        if (mat == null || mat.m_Destroyed) { reusable = false; break; }
                        mat.Inherit();
                        if (mat.m_Version != fm.Version)
                        {
                            int q;
                            bool hp;
                            if (passMode == RenderWorldNative.PassModeBuiltinForward)
                            {
                                var sh = mat.shader;
                                hp = sh == null || !sh.IsLodHidden;
                                q = hp ? mat.QueueForDraw() : 0;
                            }
                            else if (passMode == RenderWorldNative.PassModeExplicit)
                            {
                                hp = ShadowCaster(mat, out _, out _);
                                q = hp ? mat.QueueForDraw() : 0;
                            }
                            else
                            {
                                mat.GetTagListDrawInfo(passTags, out q, out _, out _, out _, out _, out _, out hp);
                            }
                            if (hp != fm.HasPass || q != fm.Queue)
                            {
                                reusable = false;
                                break;
                            }
                            fm.Version = mat.m_Version;
                        }
                    }
                }
                if (reusable)
                {
                    table.LastAnyMatVersion = anyMatVersion;
                    table.LastTexSync = texSync;
                }
            }

            if (!reusable)
            {
                s_NativeDrawTableRebuildCount++;
                if (table.MaterialCount > 0)
                {
                    Array.Clear(table.Materials, 0, table.MaterialCount);
                    table.MaterialCount = 0;
                }
                table.MaterialMap.Clear();
                if (table.FallbackMaterialCount > 0)
                {
                    Array.Clear(table.FallbackMaterials, 0, table.FallbackMaterialCount);
                    table.FallbackMaterialCount = 0;
                }
                table.FallbackMaterialMap.Clear();
                table.ClearTrackedMeshes();
                table.EntryCount = 0;
                table.Stamp++;
                if (table.Stamp == 0)
                {
                    RenderWorldNative.DrawTableReset(table.TableId, 0);
                    table.Stamp = 1;
                }
                RenderWorldNative.DrawTableReset(table.TableId, table.Stamp);
                table.IsShadows = isShadows;
                table.PassMode = passMode;
                table.LightingProfileMask = lightingProfileMask;
                table.LodEpoch = lodEpoch;
                table.PassGen = passGen;
                table.MeshVersion = meshVersion;
                table.SlotLayoutEpoch = slotLayoutEpoch;
                table.TexDestroyed = texDestroyed;
                table.WindEpoch = windEpoch;
                table.LightmapVersion = lmVersion;
                table.ProbeSetVersion = probeVersion;
                table.ReflectionVersion = reflVersion;
                table.OutsideHullStrategy = outsideHull;
                table.LppvCount = lppvCount;
                table.Pipeline = pipeline;
                table.Tags = passTags != null ? passTags.ToArray() : Array.Empty<string>();
                table.UseSortLayer = useSortLayer;
                table.ExcludeMotion = excludeMotion;
                table.AnyTextMesh = anyTextMesh;
                table.ScaleW = scaleW;
                table.ScaleH = scaleH;
                table.SkinPass = SkinnedMeshRenderer.SkinPass;
                table.SkinnedSlots.Clear();
                table.CopyTaggedFrom(tagged);
                table.LastAnyMatVersion = anyMatVersion;
                table.LastTexSync = texSync;
            }
            else
            {
                if (meshVersion != table.MeshVersion)
                {
                    RefreshCachedDrawTableMeshes(table);
                    table.MeshVersion = meshVersion;
                }
                if (table.SkinnedSlots.Count > 0 && table.SkinPass != SkinnedMeshRenderer.SkinPass)
                {
                    RefreshCachedSkinnedSlots(table);
                }
            }
            return table.Stamp;
        }

        internal static (int MaxTrackedSlots, int MaxMeshEntries) GetNativeDrawTableMeshTrackingStats()
        {
            int maxSlots = 0;
            int maxMeshes = 0;
            for (int i = 0; i < s_NativeDrawTables.Length; i++)
            {
                var t = s_NativeDrawTables[i];
                if (t == null) continue;
                if (t.TrackedMeshSlotCount > maxSlots) maxSlots = t.TrackedMeshSlotCount;
                if (t.MeshCount > maxMeshes) maxMeshes = t.MeshCount;
            }
            return (maxSlots, maxMeshes);
        }

        static int GetOrRegisterDrawTableMesh(NativeDrawTableState table, Mesh mesh, ulong meshHandle, bool isStaticBatched)
        {
            mesh.m_UsedByMeshFilter = true;
            if (table.MeshMap.TryGetValue(mesh, out int existingIdx))
            {
                ref var existing = ref table.Meshes[existingIdx];
                existing.Handle = meshHandle;
                existing.ContentVersion = mesh.m_ContentVersion;
                existing.IndicesVersion = mesh.m_IndicesVersion;
                existing.SubMeshCount = mesh.subMeshCount;
                existing.VertexCount = mesh.vertexCount;
                existing.IsStaticBatched |= isStaticBatched;
                existing.Dirty = false;
                return existingIdx;
            }
            int idx;
            if (table.FreeMeshIndexCount > 0)
            {
                idx = table.FreeMeshIndices[--table.FreeMeshIndexCount];
            }
            else
            {
                idx = table.MeshCount++;
                if (idx == table.Meshes.Length)
                    Array.Resize(ref table.Meshes, Math.Max(64, table.Meshes.Length * 2));
            }
            table.Meshes[idx] = new CachedDrawTableMesh
            {
                Mesh = mesh,
                Handle = meshHandle,
                ContentVersion = mesh.m_ContentVersion,
                IndicesVersion = mesh.m_IndicesVersion,
                SubMeshCount = mesh.subMeshCount,
                VertexCount = mesh.vertexCount,
                IsStaticBatched = isStaticBatched,
                Dirty = false,
            };
            table.MeshMap[mesh] = idx;
            return idx;
        }

        static unsafe void RefreshCachedDrawTableMeshes(NativeDrawTableState table)
        {
            bool anyDirtySlot = false;
            for (int i = 0; i < table.MeshCount; i++)
            {
                ref var cm = ref table.Meshes[i];
                var mesh = cm.Mesh;
                if (mesh is null) continue;
                if (mesh.m_Destroyed || mesh.HasGraphicsBufferSync)
                {
                    cm.Dirty = true;
                    anyDirtySlot = true;
                    table.MeshMap.Remove(mesh);
                    cm.Mesh = null;
                    if (table.FreeMeshIndexCount == table.FreeMeshIndices.Length)
                        Array.Resize(ref table.FreeMeshIndices, Math.Max(32, table.FreeMeshIndices.Length * 2));
                    table.FreeMeshIndices[table.FreeMeshIndexCount++] = i;
                    continue;
                }
                if (mesh.m_ContentVersion == cm.ContentVersion
                    && !mesh.m_Dirty
                    && mesh.m_Handle == cm.Handle
                    && mesh.m_IndicesVersion == cm.IndicesVersion
                    && mesh.subMeshCount == cm.SubMeshCount
                    && mesh.vertexCount == cm.VertexCount)
                    continue;

                // Vertex-only in-place edit on a non-static-batched mesh: re-upload GPU vertex data
                // under the retained handle without invalidating any renderer slot.
                if (!cm.IsStaticBatched
                    && mesh.subMeshCount == cm.SubMeshCount
                    && mesh.m_IndicesVersion == cm.IndicesVersion
                    && mesh.vertexCount == cm.VertexCount)
                {
                    ulong newHandle = mesh.SyncFast();
                    if (newHandle == cm.Handle && newHandle != 0UL && !mesh.HasGraphicsBufferSync)
                    {
                        cm.ContentVersion = mesh.m_ContentVersion;
                        continue;
                    }
                }

                cm.Dirty = true;
                anyDirtySlot = true;
            }

            if (anyDirtySlot)
            {
                InvalidateDirtyMeshSlots(table);

                for (int i = 0; i < table.MeshCount; i++)
                {
                    ref var cm = ref table.Meshes[i];
                    if (!cm.Dirty) continue;
                    cm.Dirty = false;
                    var mesh = cm.Mesh;
                    if (mesh is not null)
                    {
                        cm.Handle = mesh.m_Handle;
                        cm.ContentVersion = mesh.m_ContentVersion;
                        cm.IndicesVersion = mesh.m_IndicesVersion;
                        cm.SubMeshCount = mesh.subMeshCount;
                        cm.VertexCount = mesh.vertexCount;
                    }
                }
            }

            // Also invalidate cached SkinnedMeshRenderer slots whose source mesh was mutated or
            // destroyed within the same SkinPass (compare SourceContentVersion rather than m_Dirty
            // alone so shared meshes synced in-place by MeshRenderer paths still invalidate SMRs).
            if (table.SkinnedSlots.Count > 0)
            {
                long seq = s_Sequence;
                for (int i = table.SkinnedSlots.Count - 1; i >= 0; i--)
                {
                    var cs = table.SkinnedSlots[i];
                    var src = cs.SourceMesh;
                    if (src is not null && (src.m_Destroyed || src.m_ContentVersion != cs.SourceContentVersion || src.m_Dirty))
                    {
                        RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)cs.Slot, 0u,
                            RenderWorldNative.DrawSlotUncached, null, 0, 0,
                            ReadOnlySpan<NativeDrawEntry>.Empty, false, 0, 0, false, ZeroDistKey, ref seq);
                        s_NativeDrawTableSlotInvalidations++;
                        int last = table.SkinnedSlots.Count - 1;
                        if (i != last) table.SkinnedSlots[i] = table.SkinnedSlots[last];
                        table.SkinnedSlots.RemoveAt(last);
                    }
                }
            }
        }

        static unsafe void RefreshCachedSkinnedSlots(NativeDrawTableState table)
        {
            // Batch-skin any cached skinned slots already marked visible this frame (e.g. Built-in RP
            // fast path where culling stamped m_RenderedFrame without pre-skinning) or configured
            // with updateWhenOffscreen so they stay on the retained native DrawTable fast path.
            int frameCount = Time.frameCount;
            s_BuiltinSkinBatch.Clear();
            var slotsSpan = CollectionsMarshal.AsSpan(table.SkinnedSlots);
            for (int i = 0; i < slotsSpan.Length; i++)
            {
                var smr = slotsSpan[i].Renderer;
                if (smr != null && !smr.m_Destroyed && smr.m_NativeRenderSlot == slotsSpan[i].Slot
                    && smr.NeedsSkinForCurrentPass
                    && (smr.m_RenderedFrame == frameCount || smr.m_UpdateWhenOffscreen))
                {
                    s_BuiltinSkinBatch.Add(smr);
                }
            }
            if (s_BuiltinSkinBatch.Count > 0)
            {
                try
                {
                    if (SkinningNative.HasBatch && s_BuiltinSkinBatch.Count >= 2)
                        SkinnedMeshRenderer.SkinBatch(CollectionsMarshal.AsSpan(s_BuiltinSkinBatch));
                    else
                    {
                        for (int i = 0; i < s_BuiltinSkinBatch.Count; i++)
                            s_BuiltinSkinBatch[i].DrawGeometry(out _);
                    }
                }
                finally
                {
                    s_BuiltinSkinBatch.Clear();
                }
            }

            long seq = s_Sequence;
            bool useUnscaled = SkinnedMeshRenderer.UseUnscaledRigidRoot;
            for (int i = table.SkinnedSlots.Count - 1; i >= 0; i--)
            {
                var cs = table.SkinnedSlots[i];
                var smr = cs.Renderer;
                bool keep = false;
                if (smr != null && !smr.m_Destroyed && smr.m_NativeRenderSlot == cs.Slot
                    && ReferenceEquals(smr.m_Mesh, cs.SourceMesh)
                    && smr.TryGetCurrentPassSkinnedMesh(out var skinMesh, out var skinRoot)
                    && ReferenceEquals(skinMesh, cs.SkinnedMesh)
                    && ReferenceEquals(skinRoot, cs.SkinRoot)
                    && useUnscaled == cs.UnscaledModel
                    && skinMesh.subMeshCount == cs.SubMeshCount
                    && skinMesh.m_IndicesVersion == cs.IndicesVersion
                    && skinMesh.vertexCount == cs.VertexCount)
                {
                    if (cs.IsSkip)
                    {
                        keep = true;
                    }
                    else
                    {
                        // Upload this pass's deformed vertices under the retained GPU mesh handle
                        // so DrawTable entries render fresh skinning without slot churn.
                        if (skinMesh.SyncFast() == cs.MeshHandle)
                            keep = true;
                    }
                }
                if (keep)
                {
                    if (cs.SourceMesh is not null && cs.SourceContentVersion != cs.SourceMesh.m_ContentVersion)
                    {
                        cs.SourceContentVersion = cs.SourceMesh.m_ContentVersion;
                        table.SkinnedSlots[i] = cs;
                    }
                }
                else
                {
                    RenderWorldNative.DrawTableSetSlot(table.TableId, (uint)cs.Slot, 0u,
                        RenderWorldNative.DrawSlotFallback, null, 0, 0,
                        ReadOnlySpan<NativeDrawEntry>.Empty, false, 0, 0, false, ZeroDistKey, ref seq);
                    int last = table.SkinnedSlots.Count - 1;
                    if (i != last) table.SkinnedSlots[i] = table.SkinnedSlots[last];
                    table.SkinnedSlots.RemoveAt(last);
                }
            }
            table.SkinPass = SkinnedMeshRenderer.SkinPass;
        }

        static uint GetOrRegisterDrawTableMaterial(NativeDrawTableState table, Material mat, byte passMode, List<string> passTags, RendererLists.TaggedStates tagged = null)
        {
            if (table.MaterialMap.TryGetValue(mat, out uint matSlot))
                return matSlot;
            mat.Inherit();
            int queue;
            int passCount;
            ulong variantKey = 0UL;
            int shaderId = 0;
            bool hasDisabled;
            bool hasPass;
            bool enableInst = mat.enableInstancing;
            bool supportsInst = false;
            int explicitPass = -1;
            int addPass = -1;
            bool isVertexLit = false;
            bool hasGrabPass = false;
            uint taggedBlockIdx = 0u;
            Material drawnMat = mat;
            ulong handle;
            if (passMode == RenderWorldNative.PassModeBuiltinForward)
            {
                queue = mat.QueueForDraw();
                hasDisabled = mat.HasDisabledPasses;
                var sh = mat.shader;
                hasPass = sh == null || !sh.IsLodHidden;
                var passInfo = sh?.PassInfo;
                passCount = passInfo is { Found: true } ? passInfo.ForwardPasses.Count : 1;
                hasGrabPass = passInfo is { HasGrabPass: true };
                shaderId = sh != null ? sh.GetInstanceID() : 0;
                addPass = mat.PassDisabled("ForwardAdd") ? -1 : ForwardAddPass(sh);
                isVertexLit = ClassifyVertexLit(sh) != VertexLitKind.None;
                handle = hasPass && !hasDisabled ? mat.SyncFast() : 0UL;
            }
            else if (passMode == RenderWorldNative.PassModeExplicit)
            {
                // Preserve Sync of the source material even when it lacks a ShadowCaster pass.
                ulong srcHandle = mat.SyncFast();
                queue = mat.QueueForDraw();
                hasDisabled = false;
                hasPass = ShadowCaster(mat, out drawnMat, out explicitPass);
                passCount = hasPass ? 1 : 0;
                shaderId = hasPass && drawnMat?.shader != null ? drawnMat.shader.GetInstanceID() : 0;
                handle = hasPass ? (ReferenceEquals(drawnMat, mat) ? srcHandle : drawnMat.SyncFast()) : 0UL;
            }
            else
            {
                mat.GetTagListDrawInfo(passTags, out queue, out int firstPass, out passCount, out variantKey, out shaderId, out hasDisabled, out hasPass);
                supportsInst = enableInst && mat.shader != null && mat.shader.SupportsInstancingFast();
                if (tagged != null && hasPass && !hasDisabled)
                {
                    if (tagged.PassTag && passCount > 1) WarnSharedPassTagOnce();
                    int bi = tagged.IndexFor(mat, firstPass);
                    if (tagged.Block(bi).HasValue) taggedBlockIdx = (uint)(bi + 1);
                }
                handle = hasPass && !hasDisabled ? mat.SyncFast() : 0UL;
            }
            int idx = table.MaterialCount++;
            if (idx == table.Materials.Length)
                Array.Resize(ref table.Materials, table.Materials.Length * 2);
            table.Materials[idx] = new CachedDrawTableMaterial
            {
                Material = mat,
                DrawnMaterial = drawnMat,
                Version = mat.m_Version,
                Queue = queue,
                PassCount = passCount,
                ShaderId = shaderId,
                ExplicitPass = explicitPass,
                ForwardAddPass = addPass,
                VariantKey = variantKey,
                Handle = handle,
                HasPass = hasPass,
                HasDisabled = hasDisabled,
                IsVertexLit = isVertexLit,
                HasGrabPass = hasGrabPass,
                EnableInstancing = enableInst,
                SupportsInstancing = supportsInst,
                HasEnabledMotionVectorsPass = passMode == RenderWorldNative.PassModeSrpTagged && HasEnabledMotionVectorsPass(mat),
                TaggedBlockIdx = taggedBlockIdx,
            };
            matSlot = (uint)idx;
            table.MaterialMap[mat] = matSlot;
            return matSlot;
        }
    }
}
