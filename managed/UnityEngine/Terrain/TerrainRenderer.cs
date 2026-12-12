using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

namespace UnityEngine
{
    /// <summary>
    /// What draws a terrain: a renderer the camera collects like a mesh renderer's (lit, shadowed,
    /// casting) but no component of its GameObject (a terrain's GameObject has no Renderer). Its
    /// meshes are the heightmap's patches at the camera's level of detail (TerrainPatches.cs),
    /// drawn with a copy of the terrain's material template carrying the splat maps and four
    /// layers, and one material of the template's AddPassShader per four more layers; far patches
    /// use the base map (TerrainBaseMap.cs).
    /// </summary>
    /// <summary>A placed tree's part as the lights and shadows see it: its bounds in the terrain's
    /// space, the prefab renderer's materials and shadow settings.</summary>
    internal sealed class TreeRenderer : Renderer
    {
        internal Bounds m_LocalBounds;
        internal SpeedTreeWindSystem.TerrainTreeWind m_SpeedTreeWind;
        internal bool m_IsBillboard;
        internal BillboardAsset m_BillboardAsset;

        internal override Bounds GetLocalBounds() => m_LocalBounds;

        internal override Material DrawnMaterial(int i, Material material) =>
            base.DrawnMaterial(i, material ?? m_BillboardAsset?.material);
    }

    internal sealed partial class TerrainRenderer : Renderer
    {
        internal Terrain m_Terrain;
        Material m_Template;
        /// <summary>The template's values and shader the passes were made from: a change of the
        /// template's values draws (measured: tests/projects/propertyblocks `materialChanged`).</summary>
        int m_TemplateVersion = -1;
        Shader m_TemplateShader;
        Material[] m_Passes = Array.Empty<Material>();
        int m_SplatVersion = -1;
        TerrainData m_SplatData;
        Texture2D m_Holes;
        /// <summary>The data and its heights version (holes count as heights) the holes map was made
        /// from: it is made again only when they change.</summary>
        TerrainData m_HolesData;
        int m_HolesVersion = -1;
        /// <summary>Cached instanced-terrain state for the current materials and height/normal textures.</summary>
        int m_InstancedMaterialStamp;
        int m_CheckedInstancedStamp = -1;
        string m_CheckedRenderPipeline;
        int m_CheckedLodEpoch = -1;
        bool m_PassesOfferInstancing;
        bool m_BaseOffersInstancing;
        bool m_PassesInstanced;
        bool m_BaseInstanced;
        int m_BoundInstancedStamp = -1;
        bool m_BoundPassesInstanced;
        bool m_BoundBaseInstanced;
        RenderTexture m_BoundHeightmap;
        RenderTexture m_BoundNormalmap;
        int m_BoundHeightmapResolution;
        Vector3 m_BoundTerrainSize;
        internal static readonly HashSet<string> s_Warned = new HashSet<string>();

        internal static TerrainRenderer For(Terrain terrain)
        {
            var renderer = (TerrainRenderer)ComponentFactory.Create(typeof(TerrainRenderer), terrain.gameObject);
            renderer.m_Terrain = terrain;
            renderer.hideFlags = HideFlags.HideAndDontSave;
            return renderer;
        }

        internal override Bounds GetLocalBounds()
        {
            var data = m_Terrain != null ? m_Terrain.terrainData : null;
            return data != null ? data.bounds : default;
        }

        internal override void CollectDraws(FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into)
        {
            var terrain = m_Terrain;
            var data = terrain != null ? terrain.terrainData : null;
            if (data == null) return;
            terrain.UpdateNormalmap();
            if (terrain.drawHeightmap)
            {
                shadowCastingMode = terrain.shadowCastingMode;
                receiveShadows = true;
                // Bind per terrain on every collection: indices, STs and LightmapSettings can
                // change live even when TerrainData and the material template stay the same.
                lightmapIndex = terrain.lightmapIndex;
                lightmapScaleOffset = terrain.lightmapScaleOffset;
                realtimeLightmapIndex = terrain.realtimeLightmapIndex;
                realtimeLightmapScaleOffset = terrain.realtimeLightmapScaleOffset;
                m_RealtimeLightmapFromData = terrain.m_RealtimeLightmapFromData;
                m_PropertyBlock = terrain.SplatProperties;
                UpdateMaterials(terrain, data);
                if (m_Passes.Length > 0)
                {
                    UpdateBaseMaps(data);
                    UpdateInstancedTerrain(terrain, data);
                    // Each patch draws its single submesh with every splat pass, or with the base
                    // map material (TerrainBaseMap.cs).
                    m_Materials = m_DrawMaterials;
                    CollectPatches(terrain, data, camera, into);
                }
            }
            if (terrain.drawTreesAndFoliage)
            {
                CollectTrees(terrain, data, camera, into);
                CollectDetails(terrain, data, camera, into);
            }
        }

        // ------------------------------------------------------------ trees

        /// <summary>Per-prototype drawn part metadata shared across all tree instances of that
        /// prototype (replaces per-tree <see cref="TreeRenderer"/> components).</summary>
        sealed class PrototypePart
        {
            internal int ProtoIndex;
            internal Mesh Mesh;
            internal Material[] Materials;
            internal ImmediateLighting Lighting;
            internal ImmediateLighting LightingNoShadow;
            internal MotionVectorGenerationMode MotionVectorMode;
            internal bool UsesTreeProps;
            internal bool IsLegacy;
            internal bool IsBillboard;
            internal LegacyPrototype Legacy;
            internal Vector3 RootScale;
            internal LODGroup LodGroup;
            internal int CachedLodForced;
            // SpeedTree billboard LOD shared property state (zero per-frame allocs).
            internal BillboardAsset BillboardAsset;
            internal Vector4[] BbCoords;
            internal BillboardAsset BbCoordsAsset;
            internal int BbCoordsVersion = -1;
            internal readonly Dictionary<int, object> BbProperties = new Dictionary<int, object>(8);
            internal readonly BoxedVectors BbBoxes = new BoxedVectors(5);
        }

        sealed class TreeInstanceProps
        {
            internal readonly Dictionary<int, object> Properties = new Dictionary<int, object>(4);
            internal readonly BoxedVectors Boxes = new BoxedVectors(2);
        }

        sealed class TreeWindEntry
        {
            internal SpeedTreeWindSystem.TerrainTreeWind Wind;
        }

        readonly struct BillboardMeshKey : IEquatable<BillboardMeshKey>
        {
            internal readonly int PartIndex;
            internal readonly int WidthBits;
            internal readonly int HeightBits;
            internal readonly int RotationBits;

            internal BillboardMeshKey(int partIndex, float widthScale, float heightScale, float rotation)
            {
                PartIndex = partIndex;
                WidthBits = BitConverter.SingleToInt32Bits(widthScale);
                HeightBits = BitConverter.SingleToInt32Bits(heightScale);
                RotationBits = BitConverter.SingleToInt32Bits(rotation);
            }

            public bool Equals(BillboardMeshKey other) =>
                PartIndex == other.PartIndex && WidthBits == other.WidthBits
                && HeightBits == other.HeightBits && RotationBits == other.RotationBits;

            public override bool Equals(object obj) => obj is BillboardMeshKey other && Equals(other);
            public override int GetHashCode() => HashCode.Combine(PartIndex, WidthBits, HeightBits, RotationBits);
        }

        PrototypePart[] m_TreeParts = Array.Empty<PrototypePart>();
        TreeInstance[] m_TreeInstances = Array.Empty<TreeInstance>();
        uint m_NativeTreesHandle;
        int m_NativeTreesEpoch = -1;
        readonly List<SpeedTreeWindSystem.TerrainTreeWind> m_TerrainWinds = new List<SpeedTreeWindSystem.TerrainTreeWind>();
        Dictionary<int, TreeWindEntry> m_TreeWindsByTree;
        readonly List<Dictionary<int, object>> m_WindPropsPool = new List<Dictionary<int, object>>();
        int m_WindPropsPoolCursor;
        readonly Dictionary<int, TreeInstanceProps> m_TreePropStates = new Dictionary<int, TreeInstanceProps>();
        readonly Dictionary<int, LegacyTree> m_LegacyStates = new Dictionary<int, LegacyTree>();
        readonly Dictionary<BillboardMeshKey, Mesh> m_BillboardMeshCache = new Dictionary<BillboardMeshKey, Mesh>();
        TerrainData m_TreesData;
        int m_TreesVersion = -1;
        Vector3 m_TreesOrigin;

        internal int TerrainWindCountForTest => m_TerrainWinds.Count;
        internal SpeedTreeWindSystem.TerrainTreeWind GetTerrainWindForTest(int index) => m_TerrainWinds[index];

        bool HasPrototypeLodChanged()
        {
            for (int i = 0; i < m_TreeParts.Length; i++)
            {
                var part = m_TreeParts[i];
                if (part.LodGroup != null && part.LodGroup.m_Forced != part.CachedLodForced)
                    return true;
            }
            return false;
        }

        /// <summary>The trees within the tree distance, culled and prototype-batched natively in
        /// <c>unbound-world</c>, emitted directly as <see cref="FrameBuilder.DrawItem"/> entries
        /// without per-tree <see cref="TreeRenderer"/> components.</summary>
        internal void CollectTrees(Terrain terrain, TerrainData data, FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into)
        {
            var origin = terrain.GetPosition();
            if (m_TreesData != data || m_TreesVersion != data.m_TreesVersion || m_TreesOrigin != origin
                || m_NativeTreesEpoch != RenderWorldNative.ResetEpoch || HasPrototypeLodChanged())
                BuildTrees(terrain, data, origin);
            if (m_NativeTreesHandle == 0 || m_TreeParts.Length == 0 || m_TreeInstances.Length == 0) return;

            float distance = terrain.treeDistance;
            float start = Mathf.Min(distance, terrain.treeBillboardDistance);
            float fade = Mathf.Min(terrain.treeCrossFadeLength, distance - start);
            if (!(fade >= 0f)) fade = 0f;
            float meshCutoffSq = (start + fade) * (start + fade);
            float offsetFactor = 0.1f;
            if (m_Atlas != null && !float.IsNaN(m_AtlasPitch)) BillboardFactors(m_AtlasPitch, out _, out offsetFactor);

            var lodParams = camera.Camera != null
                ? NativeLodParams.From(true, LODGroup.CameraLodParams.For(camera.Camera, camera.Position))
                : default;
            var cullParams = new NativeTerrainTreeCullParams
            {
                CamPos = camera.Position,
                TreeDistance = distance,
                MeshCutoffSq = meshCutoffSq,
                HasAtlas = m_Atlas != null ? 1 : 0,
                Lod = lodParams,
            };

            if (!RenderWorldNative.TryCullTerrainTrees(m_NativeTreesHandle, in cullParams, out var visDraws, out var visBillboards))
                return;

            int layer = terrain.gameObject.layer;
            uint rlm = renderingLayerMask;
            var groups = FrameBuilder.GroupsOf(this, camera);
            m_WindPropsPoolCursor = 0;
            int lastPartIdx = -1;
            ulong cachedMeshHandle = 0;
            int cachedSubmeshes = 1;

            for (int i = 0; i < visDraws.Length; i++)
            {
                ref readonly var draw = ref visDraws[i];
                int partIdx = (int)draw.PartIndex;
                int treeIdx = (int)draw.TreeIndex;
                if ((uint)partIdx >= (uint)m_TreeParts.Length || (uint)treeIdx >= (uint)m_TreeInstances.Length)
                    continue;
                var part = m_TreeParts[partIdx];
                var worldBounds = new Bounds(draw.BoundsCenter, draw.BoundsExtents * 2f);

                if (part.IsLegacy)
                {
                    AddLegacyMesh(part, treeIdx, in draw, worldBounds, start, fade, camera.Forward, offsetFactor, layer, rlm, groups, camera, into);
                    lastPartIdx = -1;
                    continue;
                }

                if (part.IsBillboard)
                {
                    var bbAsset = part.BillboardAsset;
                    if (bbAsset == null || !bbAsset) continue;
                    ref readonly var inst = ref m_TreeInstances[treeIdx];
                    var bbMesh = GetOrCreateBillboardMesh(partIdx, part, bbAsset, inst);
                    if (bbMesh == null) continue;
                    int from = into.Count;
                    ulong bbHandle = bbMesh.SyncFast();
                    EmitTreeMeshDraws(part.Materials, bbAsset.material, bbMesh, bbHandle, Math.Max(1, bbMesh.subMeshCount),
                        draw.Model, worldBounds, part.Lighting, part.MotionVectorMode, layer, rlm, groups,
                        properties: null, windEntry: null, fallbackSingleMaterial: bbAsset.material != null, camera, into);
                    if (into.Count > from)
                    {
                        BillboardRenderer.ApplyBillboardProperties(bbAsset, camera, into, from,
                            ref part.BbCoords, ref part.BbCoordsAsset, ref part.BbCoordsVersion, part.BbProperties, part.BbBoxes);
                    }
                    lastPartIdx = -1;
                    continue;
                }

                var mesh = part.Mesh;
                if (mesh == null) continue;
                if (partIdx != lastPartIdx)
                {
                    cachedMeshHandle = mesh.SyncFast();
                    cachedSubmeshes = Math.Max(1, mesh.subMeshCount);
                    lastPartIdx = partIdx;
                }

                Dictionary<int, object> props = null;
                if (part.UsesTreeProps)
                {
                    ref readonly var inst = ref m_TreeInstances[treeIdx];
                    props = GetTreeInstanceProps(treeIdx, in inst);
                }

                TreeWindEntry windEntry = null;
                if (m_TreeWindsByTree != null)
                    m_TreeWindsByTree.TryGetValue(treeIdx, out windEntry);

                EmitTreeMeshDraws(part.Materials, fallbackMaterial: null, mesh, cachedMeshHandle, cachedSubmeshes,
                    draw.Model, worldBounds, part.Lighting, part.MotionVectorMode, layer, rlm, groups,
                    props, windEntry, fallbackSingleMaterial: false, camera, into);
            }

            AddBillboards(terrain, camera, distance, visBillboards, layer, rlm, groups, into);
        }

        Dictionary<int, object> GetTreeInstanceProps(int treeIdx, in TreeInstance tree)
        {
            if (!m_TreePropStates.TryGetValue(treeIdx, out var state))
            {
                state = new TreeInstanceProps();
                state.Properties[s_TreeInstanceColor] = state.Boxes.Box(0, (Color)tree.color);
                state.Properties[s_TreeInstanceScale] = state.Boxes.Box(1, new Vector4(tree.widthScale, tree.heightScale, tree.widthScale, 0f));
                m_TreePropStates[treeIdx] = state;
            }
            return state.Properties;
        }

        Mesh GetOrCreateBillboardMesh(int partIdx, PrototypePart part, BillboardAsset bbAsset, in TreeInstance tree)
        {
            float widthScale = tree.widthScale * part.RootScale.x;
            float heightScale = tree.heightScale * part.RootScale.y;
            var key = new BillboardMeshKey(partIdx, widthScale, heightScale, tree.rotation);
            if (m_BillboardMeshCache.TryGetValue(key, out var existing) && existing != null)
                return existing;
            float absWidth = Mathf.Abs(bbAsset.width * widthScale);
            float absHeight = Mathf.Abs(bbAsset.height * heightScale);
            var localBounds = new Bounds(
                new Vector3(0f, (bbAsset.bottom + bbAsset.height * 0.5f) * heightScale, 0f),
                new Vector3(absWidth, absHeight, absWidth));
            Mesh bbMesh;
            using (ObjectRegistry.AsAssets())
                bbMesh = new Mesh { name = "TerrainBillboard", hideFlags = HideFlags.HideAndDontSave };
            BillboardRenderer.PopulateBillboardMesh(bbMesh, bbAsset, widthScale, heightScale, tree.rotation, localBounds);
            m_BillboardMeshCache[key] = bbMesh;
            return bbMesh;
        }

        Dictionary<int, object> RentWindPropsDict()
        {
            int idx = m_WindPropsPoolCursor++;
            if (idx < m_WindPropsPool.Count)
            {
                var d = m_WindPropsPool[idx];
                d.Clear();
                return d;
            }
            var created = new Dictionary<int, object>(32);
            m_WindPropsPool.Add(created);
            return created;
        }

        void EmitTreeMeshDraws(
            Material[] materials,
            Material fallbackMaterial,
            Mesh mesh,
            ulong meshHandle,
            int submeshes,
            in Matrix4x4 model,
            in Bounds worldBounds,
            ImmediateLighting lighting,
            MotionVectorGenerationMode motionVectorMode,
            int layer,
            uint renderingLayerMask,
            FrameBuilder.SortLevel[] groups,
            Dictionary<int, object> properties,
            TreeWindEntry windEntry,
            bool fallbackSingleMaterial,
            FrameBuilder.CameraContext camera,
            List<FrameBuilder.DrawItem> into)
        {
            int end = materials != null ? materials.Length : 0;
            if (end == 0)
            {
                if (!fallbackSingleMaterial) return;
                end = 1;
            }
            float distance = FrameBuilder.Distance(camera, worldBounds.center);
            for (int i = 0; i < end; i++)
            {
                var rawMaterial = materials != null && i < materials.Length ? materials[i] : null;
                var material = rawMaterial != null && !rawMaterial.m_Destroyed ? rawMaterial : fallbackMaterial;
                if (material == null || material.m_Destroyed) material = Material.Error;
                if (material == null) continue;
                if (FrameBuilder.CollectingListDrops(material)) continue;
                material.ValidateDeferredEditorForDraw();

                var drawProps = properties;
                if (windEntry != null)
                {
                    var windDict = RentWindPropsDict();
                    if (drawProps != null)
                        foreach (var kv in drawProps) windDict[kv.Key] = kv.Value;
                    bool owned = true;
                    SpeedTreeWindSystem.ApplyTerrain(windEntry.Wind, material, isBillboard: false, motionVectorMode, windDict, ref owned);
                    drawProps = windDict.Count > 0 ? windDict : null;
                }

                int submesh = Math.Min(i, submeshes - 1);
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, submesh, 1, out long tris, out long verts);
                into.Add(new FrameBuilder.DrawItem
                {
                    Mesh = meshHandle,
                    Submesh = submesh,
                    Triangles = tris,
                    Vertices = verts,
                    Material = material,
                    Model = model,
                    Color = Color.white,
                    Queue = material.renderQueue,
                    Distance = distance,
                    Sequence = FrameBuilder.NextSequence(),
                    Groups = groups,
                    Renderer = null,
                    Lighting = lighting,
                    Bounds = worldBounds,
                    CullBounds = worldBounds,
                    Layer = layer,
                    RenderingLayerMask = renderingLayerMask,
                    MotionVectorMode = motionVectorMode,
                    Properties = drawProps,
                });
            }
        }

        void ClearTreeParts()
        {
            foreach (var wind in m_TerrainWinds) SpeedTreeWindSystem.DetachTerrain(wind);
            m_TerrainWinds.Clear();
            m_TreeWindsByTree?.Clear();
            m_TreeWindsByTree = null;
            m_TreePropStates.Clear();
            m_LegacyStates.Clear();
            foreach (var bbMesh in m_BillboardMeshCache.Values)
                if (bbMesh != null) DestroyImmediate(bbMesh);
            m_BillboardMeshCache.Clear();
            m_TreeParts = Array.Empty<PrototypePart>();
            m_TreeInstances = Array.Empty<TreeInstance>();
            if (m_NativeTreesHandle != 0)
            {
                if (m_NativeTreesEpoch == RenderWorldNative.ResetEpoch)
                    RenderWorldNative.DestroyTerrainTrees(m_NativeTreesHandle);
                m_NativeTreesHandle = 0;
            }
            m_NativeTreesEpoch = -1;
        }

        struct PrototypeWindCache
        {
            internal SpeedTreeWindAsset WindAsset;
            internal Bounds ProtoBounds;
        }

        internal void BuildTrees(Terrain terrain, TerrainData data, Vector3 origin)
        {
            ClearTreeParts();
            DestroyBillboards();
            m_TreesData = data;
            m_TreesVersion = data.m_TreesVersion;
            m_TreesOrigin = origin;
            m_NativeTreesEpoch = RenderWorldNative.ResetEpoch;

            var prototypes = data.treePrototypes;
            var size = data.size;
            m_Legacy = new LegacyPrototype[prototypes.Length];
            var windCache = new PrototypeWindCache[prototypes.Length];
            var partsList = new List<PrototypePart>(prototypes.Length * 2);
            var partDescs = new List<NativeTerrainTreePartDesc>(prototypes.Length * 2);
            bool anyLegacy = false;
            bool anyWind = false;

            for (int i = 0; i < prototypes.Length; i++)
            {
                var prefab = prototypes[i]?.prefab;
                if (!TerrainData.IsPersistentPrefab(prefab)) continue;
                var root = prefab.transform;
                var legacy = LegacyOf(prototypes[i]);
                m_Legacy[i] = legacy;
                if (legacy != null)
                {
                    anyLegacy = true;
                    var source = prefab.GetComponent<MeshRenderer>();
                    int partIdx = partsList.Count;
                    var bounds = legacy.Mesh.bounds;
                    partsList.Add(new PrototypePart
                    {
                        ProtoIndex = i,
                        Mesh = legacy.Mesh,
                        Materials = source.sharedMaterials,
                        Lighting = ImmediateLighting.Of(source.shadowCastingMode, source.receiveShadows),
                        LightingNoShadow = ImmediateLighting.Of(ShadowCastingMode.Off, source.receiveShadows),
                        MotionVectorMode = source.motionVectorGenerationMode,
                        IsLegacy = true,
                        Legacy = legacy,
                        RootScale = legacy.Scale,
                    });
                    partDescs.Add(new NativeTerrainTreePartDesc
                    {
                        ProtoIndex = (uint)i,
                        PartIndex = (uint)partIdx,
                        Flags = RenderWorldNative.TreePartFlagLegacy,
                        LodForced = -1,
                        RootRot = Quaternion.identity,
                        RootScale = legacy.Scale,
                        PartToRoot = Matrix4x4.identity,
                        MeshBoundsCenter = bounds.center,
                        MeshBoundsExtents = bounds.extents,
                    });
                    continue;
                }

                var parts = PartsOf(prefab);
                if (parts.Count == 0) continue;
                var windAsset = FindSpeedTreeWindAsset(prefab, parts);
                if (windAsset != null)
                {
                    anyWind = true;
                    windCache[i] = new PrototypeWindCache
                    {
                        WindAsset = windAsset,
                        ProtoBounds = PrototypeBounds(prefab, parts),
                    };
                }

                var group = prefab.GetComponent<LODGroup>();
                uint lodCount = 0;
                int lodForced = -1;
                float lodSize = 0f;
                Vector3 lodLocalRef = Vector3.zero;
                NativeFloat8 lodThresholds = default;
                if (group != null)
                {
                    var lods = group.m_LODs;
                    lodCount = (uint)Math.Min(lods.Length, 8);
                    lodForced = group.m_Forced;
                    lodSize = group.size;
                    lodLocalRef = group.localReferencePoint;
                    for (int l = 0; l < (int)lodCount; l++)
                        lodThresholds[l] = lods[l].screenRelativeTransitionHeight;
                }

                var rootWorldToLocal = root.worldToLocalMatrix;
                foreach (var (source, levels) in parts)
                {
                    if (source is BillboardRenderer br)
                    {
                        var bbAsset = br.billboard;
                        if (bbAsset == null || bbAsset.vertexCount == 0 || bbAsset.indexCount == 0) continue;
                        int partIdx = partsList.Count;
                        var sourceMats = br.sharedMaterials;
                        var mats = sourceMats.Length > 0 && sourceMats[0] != null
                            ? sourceMats
                            : (bbAsset.material != null ? new[] { bbAsset.material } : Array.Empty<Material>());
                        partsList.Add(new PrototypePart
                        {
                            ProtoIndex = i,
                            Materials = mats,
                            Lighting = ImmediateLighting.Of(br.shadowCastingMode, br.receiveShadows),
                            LightingNoShadow = ImmediateLighting.Of(ShadowCastingMode.Off, br.receiveShadows),
                            MotionVectorMode = br.motionVectorGenerationMode,
                            IsBillboard = true,
                            BillboardAsset = bbAsset,
                            RootScale = root.localScale,
                            LodGroup = group,
                            CachedLodForced = lodForced,
                        });
                        partDescs.Add(new NativeTerrainTreePartDesc
                        {
                            ProtoIndex = (uint)i,
                            PartIndex = (uint)partIdx,
                            Flags = RenderWorldNative.TreePartFlagBillboard | (group != null ? RenderWorldNative.TreePartFlagHasLod : 0u),
                            LodLevelsMask = (uint)levels,
                            LodCount = lodCount,
                            LodForced = lodForced,
                            LodSize = lodSize,
                            LodLocalRef = lodLocalRef,
                            RootRot = root.rotation,
                            RootScale = root.localScale,
                            PartToRoot = Matrix4x4.identity,
                            BbWidth = bbAsset.width,
                            BbHeight = bbAsset.height,
                            BbBottom = bbAsset.bottom,
                            LodThresholds = lodThresholds,
                        });
                        continue;
                    }

                    var filter = source.GetComponent<MeshFilter>();
                    var mesh = filter != null ? filter.sharedMesh : null;
                    if (mesh == null) continue;
                    int meshPartIdx = partsList.Count;
                    var meshBounds = mesh.bounds;
                    partsList.Add(new PrototypePart
                    {
                        ProtoIndex = i,
                        Mesh = mesh,
                        Materials = source.sharedMaterials,
                        Lighting = ImmediateLighting.Of(source.shadowCastingMode, source.receiveShadows),
                        LightingNoShadow = ImmediateLighting.Of(ShadowCastingMode.Off, source.receiveShadows),
                        MotionVectorMode = source.motionVectorGenerationMode,
                        UsesTreeProps = UsesTreeInstanceProperties(source.sharedMaterials),
                        RootScale = root.localScale,
                        LodGroup = group,
                        CachedLodForced = lodForced,
                    });
                    partDescs.Add(new NativeTerrainTreePartDesc
                    {
                        ProtoIndex = (uint)i,
                        PartIndex = (uint)meshPartIdx,
                        Flags = group != null ? RenderWorldNative.TreePartFlagHasLod : 0u,
                        LodLevelsMask = (uint)levels,
                        LodCount = lodCount,
                        LodForced = lodForced,
                        LodSize = lodSize,
                        LodLocalRef = lodLocalRef,
                        RootRot = root.rotation,
                        RootScale = root.localScale,
                        PartToRoot = rootWorldToLocal * source.transform.localToWorldMatrix,
                        MeshBoundsCenter = meshBounds.center,
                        MeshBoundsExtents = meshBounds.extents,
                        LodThresholds = lodThresholds,
                    });
                }
            }

            if (anyLegacy) LayOutAtlas();
            if (anyLegacy && !Compat.RenderingMeasured && Object.FindAnyObjectByType<WindZone>() != null)
                Warn("terrain trees drawn with the Soft Occlusion or Tree Creator shaders are not bent by wind zones in Unbound.");

            m_TreeParts = partsList.Count > 0 ? partsList.ToArray() : Array.Empty<PrototypePart>();
            var instances = data.treeInstances;
            m_TreeInstances = instances;
            if (m_TreeParts.Length == 0 || instances.Length == 0) return;

            var nativeInstances = new NativeTerrainTreeInstance[instances.Length];
            if (anyWind) m_TreeWindsByTree = new Dictionary<int, TreeWindEntry>();
            for (int t = 0; t < instances.Length; t++)
            {
                ref readonly var tree = ref instances[t];
                nativeInstances[t] = new NativeTerrainTreeInstance
                {
                    Position = tree.position,
                    WidthScale = tree.widthScale,
                    HeightScale = tree.heightScale,
                    Rotation = tree.rotation,
                    PrototypeIndex = tree.prototypeIndex,
                };
                if (anyWind && (uint)tree.prototypeIndex < (uint)windCache.Length && windCache[tree.prototypeIndex].WindAsset != null)
                {
                    var cached = windCache[tree.prototypeIndex];
                    var world = origin + Vector3.Scale(tree.position, size);
                    var instanceScale = new Vector3(tree.widthScale, tree.heightScale, tree.widthScale);
                    var worldBounds = new Bounds(
                        world + Vector3.Scale(cached.ProtoBounds.center, instanceScale),
                        Vector3.Scale(cached.ProtoBounds.size, new Vector3(Mathf.Abs(instanceScale.x), Mathf.Abs(instanceScale.y), Mathf.Abs(instanceScale.z))));
                    var treeWind = new SpeedTreeWindSystem.TerrainTreeWind(cached.WindAsset, worldBounds);
                    m_TerrainWinds.Add(treeWind);
                    m_TreeWindsByTree[t] = new TreeWindEntry { Wind = treeWind };
                }
            }

            var partSpan = System.Runtime.InteropServices.CollectionsMarshal.AsSpan(partDescs);
            m_NativeTreesHandle = RenderWorldNative.UpsertTerrainTrees(
                m_NativeTreesHandle, origin, size, partSpan, nativeInstances);
        }

        static SpeedTreeWindAsset FindSpeedTreeWindAsset(GameObject prefab, List<(Renderer Renderer, int Levels)> parts)
        {
            var rootTree = prefab.GetComponent<Tree>();
            if (rootTree != null && rootTree.windAsset != null) return rootTree.windAsset;
            for (int i = 0; i < parts.Count; i++)
            {
                var t = parts[i].Renderer.GetComponent<Tree>();
                if (t != null && t.windAsset != null) return t.windAsset;
            }
            return null;
        }

        static Bounds PrototypeBounds(GameObject prefab, List<(Renderer Renderer, int Levels)> parts)
        {
            var root = prefab.transform;
            var toRoot = root.worldToLocalMatrix;
            var rootScaleMatrix = Matrix4x4.TRS(Vector3.zero, root.rotation, root.localScale);
            bool any = false;
            Bounds bounds = default;
            for (int i = 0; i < parts.Count; i++)
            {
                var r = parts[i].Renderer;
                Bounds local;
                Matrix4x4 localToWorld;
                if (r is MeshRenderer mr)
                {
                    var filter = mr.GetComponent<MeshFilter>();
                    var mesh = filter != null ? filter.sharedMesh : null;
                    if (mesh == null) continue;
                    local = mesh.bounds;
                    localToWorld = mr.transform.localToWorldMatrix;
                }
                else if (r is BillboardRenderer br && br.billboard != null)
                {
                    local = br.localBounds;
                    localToWorld = br.BoundsMatrix;
                }
                else
                {
                    continue;
                }
                var partBounds = Transformed(rootScaleMatrix * (toRoot * localToWorld), local);
                if (any) bounds.Encapsulate(partBounds);
                else { bounds = partBounds; any = true; }
            }
            return bounds;
        }

        /// <summary>Whether a tree prefab without a LOD group has materials naming a BillboardShader
        /// (the Soft Occlusion and Tree Creator shaders do): the Editor draws such trees as
        /// billboards from a distance; a LOD group's trees take its levels instead.</summary>
        internal static bool NamesBillboardShader(GameObject prefab)
        {
            if (prefab.GetComponent<LODGroup>() != null) return false;
            foreach (var renderer in prefab.GetComponentsInChildren<Renderer>(true))
                foreach (var material in renderer.sharedMaterials)
                    if (material != null && material.shader != null && material.shader.GetDependency("BillboardShader") != null)
                        return true;
            return false;
        }

        /// <summary>A tree prefab's drawn mesh and billboard renderers with the LOD levels each is
        /// in: its LOD group's renderers, else its root's (the terrain draws no child renderers of
        /// a prefab without LOD levels).</summary>
        static List<(Renderer Renderer, int Levels)> PartsOf(GameObject prefab)
        {
            var result = new List<(Renderer, int)>();
            var group = prefab.GetComponent<LODGroup>();
            if (group != null)
            {
                var levels = new Dictionary<Renderer, int>();
                var lods = group.GetLODs();
                for (int i = 0; i < lods.Length && i < 31; i++)
                {
                    if (lods[i].renderers == null) continue;
                    foreach (var r in lods[i].renderers)
                        if ((r is MeshRenderer || r is BillboardRenderer) && r)
                            levels[r] = (levels.TryGetValue(r, out var bits) ? bits : 0) | (1 << i);
                }
                foreach (var pair in levels) result.Add((pair.Key, pair.Value));
                return result;
            }
            var root = prefab.GetComponent<MeshRenderer>();
            if (root != null) result.Add((root, 0));
            else Warn($"tree prefab '{prefab.name}' has no MeshRenderer on its root: the terrain draws nothing for it.");
            return result;
        }

        static bool UsesTreeInstanceProperties(Material[] materials)
        {
            foreach (var m in materials)
                if (m != null && m.shader != null && m.HasProperty("_TreeInstanceColor")) return true;
            return false;
        }

        static Bounds Transformed(Matrix4x4 m, Bounds b)
        {
            var result = new Bounds(m.MultiplyPoint3x4(b.center), Vector3.zero);
            var e = b.extents;
            for (int i = 0; i < 8; i++)
                result.Encapsulate(m.MultiplyPoint3x4(b.center + new Vector3((i & 1) != 0 ? e.x : -e.x, (i & 2) != 0 ? e.y : -e.y, (i & 4) != 0 ? e.z : -e.z)));
            return result;
        }

        internal Material[] PassesForTest => m_Passes;
        internal Material BaseMaterialForTest => m_BaseMaterial;

        internal void UpdateMaterials(Terrain terrain, TerrainData data)
        {
            var template = terrain.materialTemplate;
            if (template == null) template = BuiltinObjects.DefaultTerrainMaterial;
            if (template == null) return;
            bool sameLayout = template == m_Template && template.shader == m_TemplateShader && m_SplatData == data
                && m_SplatVersion == data.m_SplatVersion + data.m_HeightsVersion * 7919;
            if (sameLayout && template.m_Version == m_TemplateVersion) return;
            if (sameLayout)
            {
                RefreshMaterials(template, data);
                return;
            }
            m_Template = template;
            m_TemplateShader = template.shader;
            m_SplatData = data;
            m_SplatVersion = data.m_SplatVersion + data.m_HeightsVersion * 7919;
            var layers = data.terrainLayers;
            var controls = data.AlphaTextures;
            int passes = Math.Max(1, (layers.Length + 3) / 4);
            var addShader = template.shader != null ? template.shader.GetDependency("AddPassShader") : null;
            if (passes > 1 && addShader == null)
            {
                Warn($"shader '{template.shader?.name}' has no AddPassShader: the terrain '{terrain.name}' draws its first four layers only.");
                passes = 1;
            }
            var materials = new Material[passes];
            for (int p = 0; p < passes; p++)
            {
                // Every value of the template, the names set from script that its shader lacks too
                // (as CopyPropertiesFromMaterial gives the add passes; unlike new Material(source)).
                var material = p == 0 ? new Material(template, measureProfilerAllocation: true) : new Material(addShader);
                if (p > 0) material.CopyPropertiesFromMaterial(template);
                material.name = p == 0 ? template.name + " (Terrain)" : addShader.name + " (Terrain)";
                material.hideFlags = HideFlags.HideAndDontSave;
                SetLayers(material, data, layers, p * 4, p < controls.Length ? controls[p] : null);
                SetHoles(material, data);
                materials[p] = material;
            }
            foreach (var old in m_Passes) if (old != null) DestroyImmediate(old);
            m_Passes = materials;
            UpdateBaseMaterials(template, data);
            m_InstancedMaterialStamp++;
            m_TemplateVersion = template.m_Version;
        }

        /// <summary>The template's values changed (not its shader, the layers or the data): the
        /// materials made from it take them again in place, without new materials, and the base
        /// maps are made again.</summary>
        void RefreshMaterials(Material template, TerrainData data)
        {
            var layers = data.Layers;
            var controls = data.AlphaTextures;
            for (int p = 0; p < m_Passes.Length; p++)
            {
                var material = m_Passes[p];
                material.CopyPropertiesKeepingShader(template);
                SetLayers(material, data, layers, p * 4, p < controls.Length ? controls[p] : null);
                SetHoles(material, data);
            }
            RefreshBaseMaterials(template, data);
            m_InstancedMaterialStamp++;
            m_TemplateVersion = template.m_Version;
        }

        /// <summary>Binds instanced terrain heightmap, normalmap, and scale parameters onto the
        /// splat and base-map materials when <see cref="Terrain.drawInstanced"/> is enabled and
        /// their active SubShaders offer an <c>INSTANCING_ON</c> variant.</summary>
        void UpdateInstancedTerrain(Terrain terrain, TerrainData data)
        {
            if (!terrain.drawInstanced || !Compat.TerrainInstancedRenderingMeasured || !SystemInfo.supportsInstancing)
            {
                m_PassesInstanced = false;
                m_BaseInstanced = false;
                return;
            }
            string pipeline = Shader.globalRenderPipeline;
            int lodEpoch = Shader.s_LodEpoch;
            if (m_CheckedInstancedStamp != m_InstancedMaterialStamp
                || !string.Equals(m_CheckedRenderPipeline, pipeline, StringComparison.Ordinal)
                || m_CheckedLodEpoch != lodEpoch)
            {
                bool passesOk = m_Passes.Length > 0;
                bool transient = false;
                for (int p = 0; p < m_Passes.Length; p++)
                {
                    var shader = m_Passes[p]?.shader;
                    if (shader == null)
                    {
                        passesOk = false;
                        break;
                    }
                    var decl = ShaderDeclarations.Of(shader);
                    transient |= decl.Transient;
                    if (!ActiveSubShaderOffersInstancing(shader, decl))
                    {
                        passesOk = false;
                        break;
                    }
                }
                m_PassesOfferInstancing = passesOk;
                var baseShader = m_BaseMaterial?.shader;
                bool baseOk = false;
                if (baseShader != null)
                {
                    var baseDecl = ShaderDeclarations.Of(baseShader);
                    transient |= baseDecl.Transient;
                    baseOk = ActiveSubShaderOffersInstancing(baseShader, baseDecl);
                }
                m_BaseOffersInstancing = baseOk;
                if (!transient)
                {
                    m_CheckedInstancedStamp = m_InstancedMaterialStamp;
                    m_CheckedRenderPipeline = pipeline;
                    m_CheckedLodEpoch = lodEpoch;
                }
            }
            if (!m_PassesOfferInstancing && !m_BaseOffersInstancing)
            {
                m_PassesInstanced = false;
                m_BaseInstanced = false;
                return;
            }
            var heightmap = data.heightmapTexture;
            var normalmap = terrain.normalmapTexture;
            if (heightmap == null || normalmap == null)
            {
                m_PassesInstanced = false;
                m_BaseInstanced = false;
                return;
            }
            m_PassesInstanced = m_PassesOfferInstancing;
            m_BaseInstanced = m_BaseOffersInstancing;
            int res = data.heightmapResolution;
            var size = data.size;
            if (m_BoundInstancedStamp == m_InstancedMaterialStamp
                && m_BoundPassesInstanced == m_PassesInstanced
                && m_BoundBaseInstanced == m_BaseInstanced
                && ReferenceEquals(m_BoundHeightmap, heightmap)
                && ReferenceEquals(m_BoundNormalmap, normalmap)
                && m_BoundHeightmapResolution == res
                && m_BoundTerrainSize == size)
                return;
            float invRes = 1f / res;
            float invCells = 1f / Math.Max(1, res - 1);
            var recipSize = new Vector4(invRes, invRes, invCells, invCells);
            var scale = data.heightmapScale;
            // TerrainData.heightmapTexture stores raw 0..32766 in R16_UNorm (max normalized value 32766/65535);
            // scaling heightmapScale.y by 65535/32766 reconstructs full [0, size.y] after UnpackHeightmap.
            const float MaxNormalizedHeight = TerrainData.MaxHeight / 65535f;
            var hmScale = new Vector4(scale.x, scale.y / MaxNormalizedHeight, scale.z, 0f);
            if (m_PassesInstanced)
                for (int p = 0; p < m_Passes.Length; p++)
                    BindInstancedMaterial(m_Passes[p], heightmap, normalmap, recipSize, hmScale);
            if (m_BaseInstanced && m_BaseMaterial != null)
                BindInstancedMaterial(m_BaseMaterial, heightmap, normalmap, recipSize, hmScale);
            m_BoundInstancedStamp = m_InstancedMaterialStamp;
            m_BoundPassesInstanced = m_PassesInstanced;
            m_BoundBaseInstanced = m_BaseInstanced;
            m_BoundHeightmap = heightmap;
            m_BoundNormalmap = normalmap;
            m_BoundHeightmapResolution = res;
            m_BoundTerrainSize = size;
        }

        /// <summary>Checks only the shader's active SubShader (never inactive pipeline/LOD
        /// SubShaders or Fallback chains) for an <c>INSTANCING_ON</c> pass variant.</summary>
        static bool ActiveSubShaderOffersInstancing(Shader shader, ShaderDeclarations decl)
        {
            if (!decl.SubShadersKnown || decl.SubShaders.Count == 0) return false;
            var sub = shader.ActiveSubShader(null, null);
            if (sub == null)
            {
                var first = decl.SubShaders[0];
                if (first.Lod != null
                    || !ShaderDeclarations.RunsUnder(ShaderDeclarations.Tag(first.Tags, "RenderPipeline"), Shader.globalRenderPipeline))
                    return false;
                sub = first;
            }
            foreach (var sets in sub.KeywordSets)
                if (ShaderDeclarations.Offers(sets, ShaderDeclarations.InstancingKeyword))
                    return true;
            return false;
        }

        static void BindInstancedMaterial(Material material, RenderTexture heightmap, RenderTexture normalmap, Vector4 recipSize, Vector4 hmScale)
        {
            material.SetTexture(InstancedIds.HeightmapTexture, heightmap);
            material.SetTexture(InstancedIds.NormalmapTexture, normalmap);
            material.SetVector(InstancedIds.HeightmapRecipSize, recipSize);
            material.SetVector(InstancedIds.HeightmapScale, hmScale);
        }

        static class InstancedIds
        {
            internal static readonly int HeightmapTexture = Shader.PropertyToID("_TerrainHeightmapTexture");
            internal static readonly int NormalmapTexture = Shader.PropertyToID("_TerrainNormalmapTexture");
            internal static readonly int HeightmapRecipSize = Shader.PropertyToID("_TerrainHeightmapRecipSize");
            internal static readonly int HeightmapScale = Shader.PropertyToID("_TerrainHeightmapScale");
            internal static readonly int PatchInstanceData = Shader.PropertyToID("_TerrainPatchInstanceData");
        }

        /// <summary>A terrain with holes cuts them out of every material it draws with.</summary>
        void SetHoles(Material material, TerrainData data)
        {
            if (!data.HasHoles)
            {
                if (m_Holes != null)
                {
                    DestroyImmediate(m_Holes);
                    m_Holes = null;
                    m_HolesData = null;
                    m_HolesVersion = -1;
                }
                return;
            }
            material.EnableKeyword("_ALPHATEST_ON");
            material.SetTexture("_TerrainHolesTexture", HolesTexture(data));
        }

        /// <summary>A pass's four layers: the control (splat) map, each layer's textures, tiling
        /// (the terrain's size over the tile size, the offset over it) and surface values; which
        /// layers have a mask map (_LayerHasMask0-3, and the _MASKMAP keyword when any does), and
        /// the terrain's layer count (_NumLayersCount). Matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/urpterrain (masks).</summary>
        internal static void SetLayers(Material material, TerrainData data, TerrainLayer[] layers, int first, Texture2D control)
        {
            var size = data.size;
            material.SetTexture(LayerIds.Control, control);
            bool normals = false, masks = false;
            if (layers.Length == 0 && first == 0)
            {
                // No layers: the built-in grey checker (two by two squares) in 2 m tiles, as the
                // Editor shows such a terrain whatever its size (measured).
                material.SetTexture(LayerIds.Control, DefaultTextures.Red);
                material.SetTexture(LayerIds.Splat[0], BuiltinObjects.DefaultCheckerGray);
                material.SetTextureScale(LayerIds.Splat[0], new Vector2(size.x / 2f, size.z / 2f));
                material.SetTextureOffset(LayerIds.Splat[0], Vector2.zero);
                material.SetFloat(LayerIds.Metallic[0], 0f);
                material.SetFloat(LayerIds.Smoothness[0], 0f);
                material.SetFloat(LayerIds.NormalScale[0], 1f);
                material.SetTexture(LayerIds.Mask[0], null);
                material.SetFloat(LayerIds.LayerHasMask[0], 0f);
                material.SetVector(LayerIds.DiffuseRemapScale[0], Vector4.one);
                material.SetVector(LayerIds.MaskMapRemapOffset[0], Vector4.zero);
                material.SetVector(LayerIds.MaskMapRemapScale[0], Vector4.one);
                for (int k = 1; k < 4; k++) material.SetTexture(LayerIds.Splat[k], null);
                material.DisableKeyword("_NORMALMAP");
                material.DisableKeyword("_MASKMAP");
                return;
            }
            for (int k = 0; k < 4; k++)
            {
                var layer = first + k < layers.Length ? layers[first + k] : null;
                if (layer == null)
                {
                    material.SetTexture(LayerIds.Splat[k], null);
                    material.SetFloat(LayerIds.LayerHasMask[k], 0f);
                    continue;
                }
                var tile = new Vector2(Mathf.Max(layer.tileSize.x, 1e-4f), Mathf.Max(layer.tileSize.y, 1e-4f));
                material.SetTexture(LayerIds.Splat[k], layer.diffuseTexture);
                material.SetTextureScale(LayerIds.Splat[k], new Vector2(size.x / tile.x, size.z / tile.y));
                material.SetTextureOffset(LayerIds.Splat[k], new Vector2(layer.tileOffset.x / tile.x, layer.tileOffset.y / tile.y));
                // A layer without a normal map gets the flat normal texture, linear data
                // (tests/projects/urpterrain masks; unmeasured for shaders whose _NormalN default
                // is not "bump"); one without a mask the black texture (unmeasured: URP's shaders
                // ignore a layer's mask unless _LayerHasMask flags it).
                normals |= layer.normalMapTexture != null;
                material.SetTexture(LayerIds.Normal[k], layer.normalMapTexture != null ? layer.normalMapTexture : Texture2D.normalTexture);
                material.SetFloat(LayerIds.NormalScale[k], layer.normalScale);
                bool hasMask = layer.maskMapTexture != null;
                material.SetTexture(LayerIds.Mask[k], hasMask ? layer.maskMapTexture : Texture2D.blackTexture);
                masks |= hasMask;
                material.SetFloat(LayerIds.LayerHasMask[k], hasMask ? 1f : 0f);
                material.SetFloat(LayerIds.DiffuseHasAlpha[k], DiffuseHasAlpha(layer) ? 1f : 0f);
                // Made linear here, and once more by the material where the shader flags it
                // [Gamma] (URP's terrain shaders flag _Metallic0-3), as in the Unity 6000.0.71f1
                // Editor (tests/projects/urpterrain).
                material.SetFloat(LayerIds.Metallic[k], LayerMetallic(layer));
                material.SetFloat(LayerIds.Smoothness[k], LayerSmoothness(layer));
                material.SetVector(LayerIds.DiffuseRemapOffset[k], layer.diffuseRemapMin);
                material.SetVector(LayerIds.DiffuseRemapScale[k], layer.diffuseRemapMax - layer.diffuseRemapMin);
                material.SetVector(LayerIds.MaskMapRemapOffset[k], layer.maskMapRemapMin);
                material.SetVector(LayerIds.MaskMapRemapScale[k], layer.maskMapRemapMax - layer.maskMapRemapMin);
            }
            // All layers count: URP's shaders turn opacity-as-density and height blending off past
            // four, whichever pass draws.
            material.SetFloat(LayerIds.NumLayersCount, layers.Length);
            if (normals) material.EnableKeyword("_NORMALMAP");
            else material.DisableKeyword("_NORMALMAP");
            if (masks) material.EnableKeyword("_MASKMAP");
            else material.DisableKeyword("_MASKMAP");
        }

        /// <summary>The splat materials' property IDs, per layer of a pass.</summary>
        static class LayerIds
        {
            internal static readonly int Control = Shader.PropertyToID("_Control"), NumLayersCount = Shader.PropertyToID("_NumLayersCount");
            internal static readonly int[] Splat = Of("_Splat"), Normal = Of("_Normal"), NormalScale = Of("_NormalScale"), Mask = Of("_Mask"),
                LayerHasMask = Of("_LayerHasMask"), DiffuseHasAlpha = Of("_DiffuseHasAlpha"), Metallic = Of("_Metallic"), Smoothness = Of("_Smoothness"),
                DiffuseRemapOffset = Of("_DiffuseRemapOffset"), DiffuseRemapScale = Of("_DiffuseRemapScale"),
                MaskMapRemapOffset = Of("_MaskMapRemapOffset"), MaskMapRemapScale = Of("_MaskMapRemapScale");

            static int[] Of(string name) => new[] { Shader.PropertyToID(name + "0"), Shader.PropertyToID(name + "1"), Shader.PropertyToID(name + "2"), Shader.PropertyToID(name + "3") };
        }

        /// <summary>A layer's metallic value as its splat material gets it: the slider read as a
        /// gamma value, made linear in a linear-space project, as in the Unity 6000.0.71f1
        /// Editor (tests/projects/defaultreflection).</summary>
        internal static float LayerMetallic(TerrainLayer layer) =>
            QualitySettings.activeColorSpace == ColorSpace.Linear ? Mathf.GammaToLinearSpace(layer.metallic) : layer.metallic;

        /// <summary>A layer's smoothness as its splat material gets it: the shaders multiply it by
        /// the diffuse texture's alpha, so with the smoothness taken from that alpha
        /// (<see cref="TerrainLayerSmoothnessSource.DiffuseAlphaChannel"/>, a new layer's) and a
        /// diffuse format with alpha (<see cref="GraphicsFormatUtility.HasAlphaChannel(TextureFormat)"/>) it
        /// is at least 1 (the alpha alone), else the layer's smoothness; as in the Unity
        /// 6000.0.71f1 Editor (tests/projects/defaultreflection, terrain, terrainlod layers5*).</summary>
        internal static float LayerSmoothness(TerrainLayer layer) => Mathf.Max(layer.smoothness, DiffuseHasAlpha(layer) ? 1f : 0f);

        /// <summary>Whether the layer's smoothness comes from its diffuse texture's alpha: the
        /// source says so and the texture's format has alpha.</summary>
        static bool DiffuseHasAlpha(TerrainLayer layer) =>
            layer.smoothnessSource == TerrainLayerSmoothnessSource.DiffuseAlphaChannel
            && layer.diffuseTexture is Texture2D diffuse && GraphicsFormatUtility.HasAlphaChannel(diffuse.format);

        /// <summary>The holes map the shaders clip with: red 0 over a hole, one texel per cell.</summary>
        Texture2D HolesTexture(TerrainData data)
        {
            int n = data.holesResolution;
            if (m_Holes != null && m_Holes.width == n && m_HolesData == data && m_HolesVersion == data.m_HeightsVersion) return m_Holes;
            m_HolesData = data;
            m_HolesVersion = data.m_HeightsVersion;
            if (m_Holes == null || m_Holes.width != n)
            {
                if (m_Holes != null) DestroyImmediate(m_Holes);
                m_Holes = new Texture2D(n, n, TextureFormat.R8, false, true)
                {
                    name = "Terrain holes",
                    hideFlags = HideFlags.HideAndDontSave,
                    wrapMode = TextureWrapMode.Clamp,
                    filterMode = FilterMode.Point,
                };
            }
            var pixels = new byte[n * n];
            for (int y = 0; y < n; y++)
                for (int x = 0; x < n; x++)
                    pixels[y * n + x] = data.Solid(x, y) ? (byte)255 : (byte)0;
            m_Holes.SetPixelData(pixels, 0);
            m_Holes.ApplyQuietly(false);
            return m_Holes;
        }

        static void Warn(string message)
        {
            if (s_Warned.Add(message)) Debug.LogWarning("Unbound: " + message);
        }

        internal override void OnEngineDisable()
        {
            base.OnEngineDisable();
            foreach (var wind in m_TerrainWinds) SpeedTreeWindSystem.DetachTerrain(wind);
        }

        internal override void OnEngineDestroy()
        {
            base.OnEngineDestroy();
            ClearTreeParts();
            DestroyBillboards();
            foreach (var m in m_Passes) if (m != null) DestroyImmediate(m);
            m_Passes = Array.Empty<Material>();
            DestroyBaseMaterials();
            ReleaseBaseMaps();
            m_BoundHeightmap = null;
            m_BoundNormalmap = null;
            m_BoundInstancedStamp = -1;
            m_BoundPassesInstanced = false;
            m_BoundBaseInstanced = false;
            m_CheckedInstancedStamp = -1;
            m_CheckedRenderPipeline = null;
            m_CheckedLodEpoch = -1;
            m_PassesInstanced = false;
            m_BaseInstanced = false;
            if (m_Holes != null)
            {
                DestroyImmediate(m_Holes);
                m_Holes = null;
            }
            DestroyDetails();
            DestroyPatches();
            foreach (var m in m_DetailMaterials) if (m != null) DestroyImmediate(m);
            if (m_DetailAtlas != null) DestroyImmediate(m_DetailAtlas);
        }
    }
}
