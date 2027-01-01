using System;
using System.Collections.Generic;
using UnityEngine.Rendering;
using Unbound.Runtime;

namespace UnityEngine
{
    /// <summary>
    /// Static batching: combines eligible static <see cref="MeshRenderer"/> meshes sharing vertex
    /// attribute layouts into shared combined meshes (world- or root-relative baked geometry with
    /// per-renderer submesh ranges), preserving per-renderer culling bounds, negative-scale
    /// winding, and lightmap UVs while allowing <see cref="FrameBuilder"/> to merge contiguous
    /// index ranges into single draw calls.
    /// </summary>
    public sealed partial class StaticBatchingUtility
    {
        // Keep 16-bit indices for chunks <= 65,535 vertices; allow larger UInt32 chunks so
        // dense static scenes sharing a vertex layout stay in fewer combined meshes.
        const int MaxChunkVertices = 262144;
        const uint BatchingStaticFlag = 4u;

        internal sealed class SceneCombinedEntry
        {
            internal Mesh Mesh;
            internal SceneHandle Scene;
            internal int LiveRenderers;
            internal bool SceneUnloaded;
        }

        static int s_LastSceneRendererCount = -1;
        static int s_LastSceneEpoch = -1;
        static readonly List<GameObject> s_SceneCandidates = new List<GameObject>();
        static readonly List<SceneCombinedEntry> s_SceneCombinedMeshes = new List<SceneCombinedEntry>();
        static readonly Dictionary<SceneHandle, List<GameObject>> s_SceneCandidateBuckets = new Dictionary<SceneHandle, List<GameObject>>();

        internal static int SceneCombinedMeshCount => s_SceneCombinedMeshes.Count;

        public StaticBatchingUtility() { }

        public static void Combine(GameObject staticBatchRoot)
        {
            if (staticBatchRoot == null) return;
            Combine(Array.ConvertAll(staticBatchRoot.GetComponentsInChildren<MeshFilter>(), f => f.gameObject), staticBatchRoot);
        }

        /// <summary>Combines the enabled mesh renderers whose meshes have the same vertex
        /// channels, in groups of two or more (a renderer alone with its vertex layout is left as
        /// it is; measured: tests/projects/builtinfx static_batching_*).</summary>
        public static void Combine(GameObject[] gos, GameObject staticBatchRoot)
        {
            CombineInternal(gos, staticBatchRoot, requireReadable: true, trackSceneCombined: false, sceneHandle: default);
        }

        static bool? s_StandaloneStaticBatchingEnabled;

        /// <summary>Resets cached scene-static scan state on domain/test reset and destroys
        /// runtime combined meshes created by automatic Play-mode scene batching.</summary>
        internal static void ResetDomainState()
        {
            s_LastSceneRendererCount = -1;
            s_LastSceneEpoch = -1;
            s_StandaloneStaticBatchingEnabled = null;
            s_SceneCandidates.Clear();
            s_SceneCandidateBuckets.Clear();
            if (s_SceneCombinedMeshes.Count > 0)
            {
                for (int i = 0; i < s_SceneCombinedMeshes.Count; i++)
                {
                    var entry = s_SceneCombinedMeshes[i];
                    var mesh = entry.Mesh;
                    entry.Mesh = null;
                    entry.SceneUnloaded = true;
                    entry.LiveRenderers = 0;
                    if (mesh is not null && !mesh.m_Destroyed)
                        Object.DestroyImmediate(mesh);
                }
                s_SceneCombinedMeshes.Clear();
            }
        }

        /// <summary>Releases a destroyed <see cref="MeshRenderer"/>'s reference to any static-batch
        /// combined mesh, immediately destroying an unloaded scene's combined mesh once its last
        /// surviving (e.g. <c>DontDestroyOnLoad</c> or moved) renderer is destroyed.</summary>
        internal static void OnRendererDestroyed(MeshRenderer renderer)
        {
            if (renderer is null) return;
            renderer.m_StaticBatchCombinedMesh = null;
            renderer.m_StaticBatchRoot = null;
            renderer.m_StaticBatchSubMeshes = null;
            var entry = renderer.m_StaticBatchSceneEntry;
            if (entry == null) return;
            renderer.m_StaticBatchSceneEntry = null;
            if (entry.LiveRenderers > 0)
                entry.LiveRenderers--;
            if (entry.SceneUnloaded && entry.LiveRenderers <= 0)
                DestroySceneCombinedEntry(entry);
        }

        /// <summary>Marks scene-owned automatic static-batch combined meshes for <paramref name="scene"/>
        /// as unloaded and destroys every combined mesh whose renderers have all been destroyed.
        /// Any combined mesh still referenced by a surviving renderer (for example moved to
        /// <c>DontDestroyOnLoad</c> or another scene) stays alive until that renderer is destroyed.</summary>
        internal static void SceneUnloaded(SceneHandle scene)
        {
            s_LastSceneRendererCount = -1;
            s_LastSceneEpoch = -1;
            if (s_SceneCombinedMeshes.Count == 0) return;
            for (int i = 0; i < s_SceneCombinedMeshes.Count; i++)
            {
                var entry = s_SceneCombinedMeshes[i];
                if (entry.Scene == scene)
                    entry.SceneUnloaded = true;
            }
            PruneUnusedCombinedMeshes();
        }

        /// <summary>Destroys any already-unloaded scene combined meshes with no remaining live
        /// renderers and drops entries whose meshes were manually destroyed.</summary>
        internal static void PruneUnusedCombinedMeshes()
        {
            if (s_SceneCombinedMeshes.Count == 0) return;
            for (int i = s_SceneCombinedMeshes.Count - 1; i >= 0; i--)
            {
                var entry = s_SceneCombinedMeshes[i];
                var mesh = entry.Mesh;
                if (mesh is null || mesh.m_Destroyed || (entry.SceneUnloaded && entry.LiveRenderers <= 0))
                {
                    s_SceneCombinedMeshes.RemoveAt(i);
                    entry.Mesh = null;
                    if (mesh is not null && !mesh.m_Destroyed)
                        Object.DestroyImmediate(mesh);
                }
            }
        }

        static void DestroySceneCombinedEntry(SceneCombinedEntry entry)
        {
            var mesh = entry.Mesh;
            entry.Mesh = null;
            s_SceneCombinedMeshes.Remove(entry);
            if (mesh is not null && !mesh.m_Destroyed)
                Object.DestroyImmediate(mesh);
        }

        static bool IsStandaloneStaticBatchingEnabled()
        {
            if (s_StandaloneStaticBatchingEnabled.HasValue)
                return s_StandaloneStaticBatchingEnabled.Value;
            bool enabled = true;
            if (Native.IsReady || Native.DocumentLoaderOverride != null)
            {
                string path = null;
                if (!string.IsNullOrEmpty(ProjectInfo.ProjectPath))
                {
                    string direct = System.IO.Path.Combine(ProjectInfo.ProjectPath, "ProjectSettings", "ProjectSettings.asset");
                    if (System.IO.File.Exists(direct) || System.IO.File.Exists(direct + ".udoc"))
                        path = direct;
                    else
                    {
                        string underAssets = System.IO.Path.Combine(ProjectInfo.ProjectPath, "assets", "ProjectSettings", "ProjectSettings.asset");
                        if (System.IO.File.Exists(underAssets) || System.IO.File.Exists(underAssets + ".udoc"))
                            path = underAssets;
                    }
                }
                path ??= "ProjectSettings/ProjectSettings.asset";
                string targetName = Application.platform switch
                {
                    RuntimePlatform.Android => "Android",
                    RuntimePlatform.IPhonePlayer => "iPhone",
                    RuntimePlatform.WebGLPlayer => "WebGL",
                    _ => "Standalone",
                };
                try
                {
                    foreach (var doc in Native.LoadDocuments(path))
                    {
                        if (doc.ClassId != 129) continue;
                        var list = doc.Body.Get("m_BuildTargetBatching");
                        if (list?.Items == null) break;
                        for (int i = 0; i < list.Items.Length; i++)
                        {
                            var entry = list.Items[i];
                            if (string.Equals(entry?.Get("m_BuildTarget")?.AsString(), targetName, StringComparison.OrdinalIgnoreCase))
                            {
                                if (entry.Get("m_StaticBatching") is YNode sb)
                                    enabled = sb.AsInt(1) != 0;
                                break;
                            }
                        }
                        break;
                    }
                }
                catch { }
            }
            s_StandaloneStaticBatchingEnabled = enabled;
            return enabled;
        }

        /// <summary>Automatically static-batches newly registered scene <c>BatchingStatic</c>
        /// renderers when <c>PlayerSettings</c> enables static batching for the active build target.
        /// O(1) no-op on steady-state frames.</summary>
        internal static void CombineSceneStaticIfNeeded()
        {
            // Automatic static batching combines BatchingStatic meshes into runtime-only
            // "Combined Mesh (root: scene)" assets during Play mode / standalone player builds only.
            // Never overwrite Edit-mode MeshFilter.m_Mesh references (saving or Play-mode
            // snapshotting would serialize unpersisted runtime meshes as {fileID: 0}).
            if (!Application.IsPlayingRuntime)
                return;
            int regCount = RenderRegistry.Renderers.Count;
            int epoch = RenderRegistry.Renderers.Generation;
            if (regCount == s_LastSceneRendererCount && epoch == s_LastSceneEpoch)
                return;
            s_LastSceneRendererCount = regCount;
            s_LastSceneEpoch = epoch;
            if (regCount < 2) return;
            bool staticEnabled = ProjectInfo.IsStandalonePlayer
                ? IsStandaloneStaticBatchingEnabled()
                : EditorHooks.Current.IsStaticBatchingEnabled(EditorHooks.Current.ActiveBuildTarget);
            if (!staticEnabled)
                return;
            s_SceneCandidates.Clear();
            var renderers = RenderRegistry.Renderers;
            int cap = renderers.SlotCapacity;
            bool multiScene = false;
            SceneHandle singleScene = default;
            for (int i = 0; i < cap; i++)
            {
                var r = renderers.SlotAt(i);
                if (r is not MeshRenderer mr || mr.m_Destroyed || !mr.enabled) continue;
                if (mr.m_StaticBatched || mr.m_StaticBatchChecked || mr.m_GpuDriven) continue;
                var go = mr.m_GameObject;
                if (go == null || !go.activeInHierarchy) continue;
                if ((go.m_StaticEditorFlags & BatchingStaticFlag) == 0) continue;
                mr.m_StaticBatchChecked = true;
                if (s_SceneCandidates.Count == 0) singleScene = go.m_Scene;
                else if (go.m_Scene != singleScene) multiScene = true;
                s_SceneCandidates.Add(go);
            }
            if (s_SceneCandidates.Count < 2)
            {
                s_SceneCandidates.Clear();
                return;
            }
            long t0 = EditorSession.PlayPerfNow();
            int totalCandidates = s_SceneCandidates.Count;
            if (!multiScene)
            {
                try
                {
                    CombineInternal(s_SceneCandidates, staticBatchRoot: null, requireReadable: false, trackSceneCombined: true, sceneHandle: singleScene);
                }
                finally
                {
                    s_SceneCandidates.Clear();
                }
            }
            else
            {
                // Partition automatic scene static batches by owning scene so unloading one
                // additive scene releases its combined meshes without disturbing other scenes.
                s_SceneCandidateBuckets.Clear();
                try
                {
                    for (int i = 0; i < s_SceneCandidates.Count; i++)
                    {
                        var go = s_SceneCandidates[i];
                        if (!s_SceneCandidateBuckets.TryGetValue(go.m_Scene, out var bucket))
                            s_SceneCandidateBuckets[go.m_Scene] = bucket = new List<GameObject>();
                        bucket.Add(go);
                    }
                    s_SceneCandidates.Clear();
                    foreach (var kv in s_SceneCandidateBuckets)
                    {
                        if (kv.Value.Count >= 2)
                            CombineInternal(kv.Value, staticBatchRoot: null, requireReadable: false, trackSceneCombined: true, sceneHandle: kv.Key);
                    }
                }
                finally
                {
                    s_SceneCandidates.Clear();
                    s_SceneCandidateBuckets.Clear();
                }
            }
            if (EditorSession.PlayPerfEnabled)
                EditorSession.PlayPerfLog($"StaticBatching combined={totalCandidates} meshes={s_SceneCombinedMeshes.Count} ms={EditorSession.PlayPerfMs(t0):F1}ms");
        }

        struct Candidate
        {
            internal MeshRenderer Renderer;
            internal MeshFilter Filter;
            internal Mesh SourceMesh;
            internal int PrimaryMaterialId;
            internal int LightmapIndex;
            internal int VertexCount;
            internal bool BakeLightmapUV;
        }

        struct GroupKey : IEquatable<GroupKey>
        {
            internal int Channels;
            internal bool BakeLightmapUV;

            public bool Equals(GroupKey other) => Channels == other.Channels && BakeLightmapUV == other.BakeLightmapUV;
            public override bool Equals(object obj) => obj is GroupKey other && Equals(other);
            public override int GetHashCode() => HashCode.Combine(Channels, BakeLightmapUV);
        }

        static void CombineInternal(IReadOnlyList<GameObject> gos, GameObject staticBatchRoot, bool requireReadable, bool trackSceneCombined, SceneHandle sceneHandle)
        {
            if (gos == null || gos.Count < 2) return;
            var root = staticBatchRoot != null ? staticBatchRoot.transform : null;
            var toRoot = root != null ? root.worldToLocalMatrix : Matrix4x4.identity;
            var seen = new HashSet<MeshRenderer>(ReferenceEqualityComparer.Instance);
            var groups = new Dictionary<GroupKey, List<Candidate>>();

            bool isMobile = ProjectInfo.IsAndroidPlayer || ProjectInfo.IsIosPlayer;
            bool isMobileBuiltinRp = trackSceneCombined && isMobile && GraphicsSettings.currentRenderPipeline == null;
            bool isMobileSrp = trackSceneCombined && isMobile && GraphicsSettings.currentRenderPipeline != null;

            // Phase 1: Filter and group strictly from mesh metadata (vertexCount, deferred channel
            // bits, submesh topology) WITHOUT calling EnsureModelLoaded(), so unbatchable,
            // disabled-batching, singleton, and GPU-instanced meshes never trigger disk/APK
            // `.umesh`/`.udoc` re-hydration.
            for (int g = 0; g < gos.Count; g++)
            {
                var go = gos[g];
                if (go == null) continue;
                var renderer = go.GetComponent<MeshRenderer>();
                if (renderer == null || !renderer.enabled || renderer.m_StaticBatched || renderer.m_GpuDriven) continue;
                if (renderer.additionalVertexStreams != null || renderer.enlightenVertexStream != null) continue;
                if (TextMesh.Of(go) != null) continue;
                var filter = go.GetComponent<MeshFilter>();
                var mesh = filter != null ? filter.m_Mesh : null;
                if (mesh == null) continue;
                if (requireReadable && !mesh.ScriptsCanRead)
                {
                    Debug.LogWarning($"Cannot combine mesh that does not allow access: {mesh.name}");
                    continue;
                }
                // On mobile Built-in Forward RP, the native draw table does not coalesce
                // ForwardBase static-batch index ranges (`allow_static_coalesce = !is_builtin_forward`),
                // so re-hydrating deferred `.umesh`/`.asset` meshes on Frame 1 only adds
                // CPU/GLES stall and duplicates VRAM without reducing ForwardBase draw calls.
                if (isMobileBuiltinRp && mesh.m_DeferredModel)
                    continue;
                if (mesh.HasPackedRenderChannels() || mesh.m_StreamVertexCount >= 0 || mesh.m_CpuDataReleased) continue;
                int vCount = mesh.vertexCount;
                int sCount = mesh.m_SubMeshes.Count;
                if (vCount == 0 || sCount == 0 || vCount > MaxChunkVertices) continue;
                bool allTriangles = true;
                for (int s = 0; s < sCount; s++)
                {
                    if (mesh.m_SubMeshes[s].Topology != MeshTopology.Triangles)
                    {
                        allTriangles = false;
                        break;
                    }
                }
                if (!allTriangles) continue;
                var mats = renderer.m_Materials;
                if (HasDisableBatchingMaterial(mats)) continue;
                if (!seen.Add(renderer)) continue;

                bool hasBakedLm = renderer.lightmapIndex >= 0 && renderer.lightmapIndex < 0xFFFE
                    && (renderer.realtimeLightmapIndex < 0 || renderer.realtimeLightmapIndex >= 0xFFFE);
                bool bakeLm = hasBakedLm
                    && (mesh.HasVertexAttribute(VertexAttribute.TexCoord1) || mesh.HasVertexAttribute(VertexAttribute.TexCoord0));
                int channels = Channels(mesh);
                var key = new GroupKey { Channels = channels, BakeLightmapUV = bakeLm };
                if (!groups.TryGetValue(key, out var list))
                    groups[key] = list = new List<Candidate>();
                int matId = mats != null && mats.Length > 0 && mats[0] != null ? mats[0].GetInstanceID() : 0;
                list.Add(new Candidate
                {
                    Renderer = renderer,
                    Filter = filter,
                    SourceMesh = mesh,
                    PrimaryMaterialId = matId,
                    LightmapIndex = hasBakedLm ? renderer.lightmapIndex : -1,
                    VertexCount = vCount,
                    BakeLightmapUV = bakeLm,
                });
            }

            string combinedName = staticBatchRoot != null
                ? $"Combined Mesh (root: {staticBatchRoot.name})"
                : "Combined Mesh (root: scene)";

            HashSet<Mesh> hydratedMeshes = null;

            foreach (var kv in groups)
            {
                var list = kv.Value;
                if (list.Count < 2) continue;

                if (trackSceneCombined)
                {
                    FilterAutomaticSceneCandidates(list, skipMobileSrpInstanced: isMobileSrp);
                    if (list.Count < 2) continue;
                }

                // Phase 2: Hydrate only unique deferred meshes that survived into a batchable group.
                bool needsPrune = false;
                for (int i = 0; i < list.Count; i++)
                {
                    var src = list[i].SourceMesh;
                    if (src.m_DeferredModel)
                    {
                        hydratedMeshes ??= new HashSet<Mesh>(ReferenceEqualityComparer.Instance);
                        if (hydratedMeshes.Add(src))
                            src.EnsureModelLoaded();
                    }
                    if (src.HasPackedRenderChannels() || src.m_StreamVertexCount >= 0
                        || src.m_Vertices == null || src.m_Vertices.Length == 0 || src.m_Vertices.Length > MaxChunkVertices)
                    {
                        needsPrune = true;
                    }
                }
                if (needsPrune)
                {
                    int write = 0;
                    for (int i = 0; i < list.Count; i++)
                    {
                        var src = list[i].SourceMesh;
                        if (src.HasPackedRenderChannels() || src.m_StreamVertexCount >= 0
                            || src.m_Vertices == null || src.m_Vertices.Length == 0 || src.m_Vertices.Length > MaxChunkVertices)
                            continue;
                        list[write++] = list[i];
                    }
                    if (write < list.Count)
                        list.RemoveRange(write, list.Count - write);
                    if (list.Count < 2) continue;
                }

                // Sort by (Material, LightmapIndex) so renderers sharing the same material and
                // lightmap receive contiguous index ranges in the combined mesh's index buffer.
                list.Sort((a, b) =>
                {
                    int c = a.PrimaryMaterialId.CompareTo(b.PrimaryMaterialId);
                    if (c != 0) return c;
                    return a.LightmapIndex.CompareTo(b.LightmapIndex);
                });

                int start = 0;
                while (start < list.Count)
                {
                    int chunkVerts = 0;
                    int end = start;
                    while (end < list.Count)
                    {
                        int v = list[end].SourceMesh.m_Vertices.Length;
                        if (end > start && chunkVerts + v > MaxChunkVertices) break;
                        chunkVerts += v;
                        end++;
                    }
                    int chunkCount = end - start;
                    if (chunkCount >= 2)
                        BuildChunk(list, start, end, chunkVerts, kv.Key, root, in toRoot, combinedName, trackSceneCombined, sceneHandle);
                    start = end;
                }
            }
        }

        /// <summary>Filters automatic scene static-batch candidates before hydration so meshes that
        /// cannot coalesce any draw call (unique material/lightmap singletons, or mobile SRP groups
        /// already coalesced by native hardware auto-instancing) avoid CPU combining and VRAM
        /// duplication.</summary>
        static void FilterAutomaticSceneCandidates(List<Candidate> list, bool skipMobileSrpInstanced)
        {
            if (skipMobileSrpInstanced && list.Count >= 2)
            {
                var instCounts = new Dictionary<(Mesh Mesh, int MatId), int>();
                for (int i = 0; i < list.Count; i++)
                {
                    var cand = list[i];
                    if (cand.LightmapIndex >= 0 || cand.SourceMesh.m_SubMeshes.Count != 1) continue;
                    var mr = cand.Renderer;
                    if (!mr.HasNoPropertyBlocks) continue;
                    var mats = mr.m_Materials;
                    if (mats == null || mats.Length == 0 || !CanAutoInstanceMaterial(mats[0])) continue;
                    var instKey = (cand.SourceMesh, cand.PrimaryMaterialId);
                    instCounts[instKey] = instCounts.TryGetValue(instKey, out int n) ? n + 1 : 1;
                }
                if (instCounts.Count > 0)
                {
                    int write = 0;
                    for (int i = 0; i < list.Count; i++)
                    {
                        var cand = list[i];
                        bool alreadyInstanced = false;
                        if (cand.LightmapIndex < 0 && cand.SourceMesh.m_SubMeshes.Count == 1 && cand.Renderer.HasNoPropertyBlocks)
                        {
                            var mats = cand.Renderer.m_Materials;
                            if (mats != null && mats.Length > 0 && CanAutoInstanceMaterial(mats[0])
                                && instCounts.TryGetValue((cand.SourceMesh, cand.PrimaryMaterialId), out int n) && n >= 2)
                            {
                                alreadyInstanced = true;
                            }
                        }
                        if (!alreadyInstanced)
                            list[write++] = cand;
                    }
                    if (write < list.Count)
                        list.RemoveRange(write, list.Count - write);
                    if (list.Count < 2) return;
                }
            }

            // Drop singleton (MaterialId, LightmapIndex) candidates that share no submesh material
            // and lightmap with any other candidate in the group (zero draw-call coalescing gain).
            var matLmCounts = new Dictionary<(int MatId, int Lm), int>(list.Count);
            HashSet<(int MatId, int Lm)> multiSeen = null;
            for (int i = 0; i < list.Count; i++)
            {
                var cand = list[i];
                int subCount = cand.SourceMesh.m_SubMeshes.Count;
                if (subCount <= 1)
                {
                    var key = (cand.PrimaryMaterialId, cand.LightmapIndex);
                    matLmCounts[key] = matLmCounts.TryGetValue(key, out int n) ? n + 1 : 1;
                }
                else
                {
                    multiSeen ??= new HashSet<(int, int)>();
                    multiSeen.Clear();
                    var mats = cand.Renderer.m_Materials;
                    for (int s = 0; s < subCount; s++)
                    {
                        var mat = mats != null && s < mats.Length ? mats[s] : null;
                        var key = (mat != null ? mat.GetInstanceID() : 0, cand.LightmapIndex);
                        if (multiSeen.Add(key))
                            matLmCounts[key] = matLmCounts.TryGetValue(key, out int n) ? n + 1 : 1;
                    }
                }
            }

            int keep = 0;
            for (int i = 0; i < list.Count; i++)
            {
                var cand = list[i];
                bool shared = false;
                int subCount = cand.SourceMesh.m_SubMeshes.Count;
                if (subCount <= 1)
                {
                    shared = matLmCounts.TryGetValue((cand.PrimaryMaterialId, cand.LightmapIndex), out int n) && n >= 2;
                }
                else
                {
                    var mats = cand.Renderer.m_Materials;
                    for (int s = 0; s < subCount; s++)
                    {
                        var mat = mats != null && s < mats.Length ? mats[s] : null;
                        var key = (mat != null ? mat.GetInstanceID() : 0, cand.LightmapIndex);
                        if (matLmCounts.TryGetValue(key, out int n) && n >= 2)
                        {
                            shared = true;
                            break;
                        }
                    }
                }
                if (shared)
                    list[keep++] = cand;
            }
            if (keep < list.Count)
                list.RemoveRange(keep, list.Count - keep);
        }

        static unsafe void BuildChunk(List<Candidate> list, int start, int end, int totalVertices,
            GroupKey key, Transform root, in Matrix4x4 toRoot, string combinedName, bool trackSceneCombined, SceneHandle sceneHandle)
        {
            int channels = key.Channels;
            bool hasNormals = (channels & 1) != 0;
            bool hasTangents = (channels & 2) != 0;
            bool hasColors = (channels & 4) != 0;
            bool bakeLmUv = key.BakeLightmapUV;

            var positions = new Vector3[totalVertices];
            var normals = hasNormals ? new Vector3[totalVertices] : null;
            var tangents = hasTangents ? new Vector4[totalVertices] : null;
            var colors = hasColors ? new Color32[totalVertices] : null;
            var uvs = new Vector4[8][];
            var uvDims = new int[8];
            for (int ch = 0; ch < 8; ch++)
            {
                bool present = (channels & (8 << ch)) != 0 || (ch == 1 && bakeLmUv);
                if (present)
                {
                    uvs[ch] = new Vector4[totalVertices];
                    uvDims[ch] = (channels & (8 << ch)) != 0 ? (((channels >> (16 + 2 * ch)) & 3) + 1) : 2;
                }
            }

            var count = end - start;
            var combined = new Mesh { name = combinedName };
            combined.indexFormat = totalVertices > 65535 ? IndexFormat.UInt32 : IndexFormat.UInt16;
            combined.m_SubMeshes.Clear();

            var localMatrices = new Matrix4x4[count];
            var submeshEntries = new List<SubmeshEntry>(count * 2);

            float minX = float.PositiveInfinity, minY = float.PositiveInfinity, minZ = float.PositiveInfinity;
            float maxX = float.NegativeInfinity, maxY = float.NegativeInfinity, maxZ = float.NegativeInfinity;

            int vertexOffset = 0;
            for (int cIdx = 0; cIdx < count; cIdx++)
            {
                var cand = list[start + cIdx];
                var mr = cand.Renderer;
                var src = cand.SourceMesh;
                var localToRoot = toRoot * mr.transform.localToWorldMatrix;
                localMatrices[cIdx] = localToRoot;

                float m00 = localToRoot.m00, m01 = localToRoot.m01, m02 = localToRoot.m02, m03 = localToRoot.m03;
                float m10 = localToRoot.m10, m11 = localToRoot.m11, m12 = localToRoot.m12, m13 = localToRoot.m13;
                float m20 = localToRoot.m20, m21 = localToRoot.m21, m22 = localToRoot.m22, m23 = localToRoot.m23;

                bool isIdentity = m00 == 1f && m01 == 0f && m02 == 0f && m03 == 0f
                    && m10 == 0f && m11 == 1f && m12 == 0f && m13 == 0f
                    && m20 == 0f && m21 == 0f && m22 == 1f && m23 == 0f;

                float det = isIdentity ? 1f : Determinant3(in localToRoot);
                bool mirrored = det < 0f;
                Matrix4x4 normMat = default;
                bool hasInvT = !isIdentity && TryInverseTranspose3x3(in localToRoot, det, out normMat);

                var srcVerts = src.m_Vertices;
                int vCount = srcVerts.Length;
                fixed (Vector3* pSrcV = srcVerts)
                fixed (Vector3* pDstV = positions)
                {
                    Vector3* dstV = pDstV + vertexOffset;
                    if (isIdentity)
                    {
                        for (int i = 0; i < vCount; i++)
                        {
                            Vector3 v = pSrcV[i];
                            dstV[i] = v;
                            minX = v.x < minX ? v.x : minX;
                            minY = v.y < minY ? v.y : minY;
                            minZ = v.z < minZ ? v.z : minZ;
                            maxX = v.x > maxX ? v.x : maxX;
                            maxY = v.y > maxY ? v.y : maxY;
                            maxZ = v.z > maxZ ? v.z : maxZ;
                        }
                    }
                    else
                    {
                        for (int i = 0; i < vCount; i++)
                        {
                            Vector3 v = pSrcV[i];
                            float px = m00 * v.x + m01 * v.y + m02 * v.z + m03;
                            float py = m10 * v.x + m11 * v.y + m12 * v.z + m13;
                            float pz = m20 * v.x + m21 * v.y + m22 * v.z + m23;
                            dstV[i] = new Vector3(px, py, pz);
                            minX = px < minX ? px : minX;
                            minY = py < minY ? py : minY;
                            minZ = pz < minZ ? pz : minZ;
                            maxX = px > maxX ? px : maxX;
                            maxY = py > maxY ? py : maxY;
                            maxZ = pz > maxZ ? pz : maxZ;
                        }
                    }
                }

                if (hasNormals)
                {
                    var srcN = src.m_Normals;
                    int srcNLen = srcN != null ? srcN.Length : 0;
                    float n00 = hasInvT ? normMat.m00 : m00, n01 = hasInvT ? normMat.m01 : m01, n02 = hasInvT ? normMat.m02 : m02;
                    float n10 = hasInvT ? normMat.m10 : m10, n11 = hasInvT ? normMat.m11 : m11, n12 = hasInvT ? normMat.m12 : m12;
                    float n20 = hasInvT ? normMat.m20 : m20, n21 = hasInvT ? normMat.m21 : m21, n22 = hasInvT ? normMat.m22 : m22;
                    fixed (Vector3* pSrcN = srcN)
                    fixed (Vector3* pDstN = normals)
                    {
                        Vector3* dstN = pDstN + vertexOffset;
                        int directCount = Math.Min(vCount, srcNLen);
                        for (int i = 0; i < directCount; i++)
                        {
                            Vector3 n = pSrcN[i];
                            float nx = n00 * n.x + n01 * n.y + n02 * n.z;
                            float ny = n10 * n.x + n11 * n.y + n12 * n.z;
                            float nz = n20 * n.x + n21 * n.y + n22 * n.z;
                            float sq = nx * nx + ny * ny + nz * nz;
                            if (sq > 1e-24f)
                            {
                                float inv = 1f / MathF.Sqrt(sq);
                                dstN[i] = new Vector3(nx * inv, ny * inv, nz * inv);
                            }
                            else dstN[i] = Vector3.zero;
                        }
                        if (directCount < vCount)
                        {
                            float ux = n01, uy = n11, uz = n21;
                            float sq = ux * ux + uy * uy + uz * uz;
                            Vector3 fallbackN = sq > 1e-24f
                                ? new Vector3(ux, uy, uz) * (1f / MathF.Sqrt(sq))
                                : Vector3.zero;
                            for (int i = directCount; i < vCount; i++)
                                dstN[i] = fallbackN;
                        }
                    }
                }

                if (hasTangents)
                {
                    var srcT = src.m_Tangents;
                    int srcTLen = srcT != null ? srcT.Length : 0;
                    float wSign = mirrored ? -1f : 1f;
                    fixed (Vector4* pSrcT = srcT)
                    fixed (Vector4* pDstT = tangents)
                    {
                        Vector4* dstT = pDstT + vertexOffset;
                        int directCount = Math.Min(vCount, srcTLen);
                        for (int i = 0; i < directCount; i++)
                        {
                            Vector4 t = pSrcT[i];
                            float dx = m00 * t.x + m01 * t.y + m02 * t.z;
                            float dy = m10 * t.x + m11 * t.y + m12 * t.z;
                            float dz = m20 * t.x + m21 * t.y + m22 * t.z;
                            float sq = dx * dx + dy * dy + dz * dz;
                            if (sq > 1e-24f)
                            {
                                float inv = 1f / MathF.Sqrt(sq);
                                dstT[i] = new Vector4(dx * inv, dy * inv, dz * inv, t.w * wSign);
                            }
                            else dstT[i] = new Vector4(0f, 0f, 0f, t.w * wSign);
                        }
                        if (directCount < vCount)
                        {
                            float sq = m00 * m00 + m10 * m10 + m20 * m20;
                            Vector4 fallbackT = sq > 1e-24f
                                ? new Vector4(m00 / MathF.Sqrt(sq), m10 / MathF.Sqrt(sq), m20 / MathF.Sqrt(sq), wSign)
                                : new Vector4(0f, 0f, 0f, wSign);
                            for (int i = directCount; i < vCount; i++)
                                dstT[i] = fallbackT;
                        }
                    }
                }

                if (hasColors)
                {
                    var srcC = src.m_Colors;
                    if (srcC != null && srcC.Length >= vCount)
                        Array.Copy(srcC, 0, colors, vertexOffset, vCount);
                    else
                    {
                        var white = new Color32(255, 255, 255, 255);
                        int copyLen = srcC != null ? Math.Min(srcC.Length, vCount) : 0;
                        if (copyLen > 0) Array.Copy(srcC, 0, colors, vertexOffset, copyLen);
                        for (int i = copyLen; i < vCount; i++)
                            colors[vertexOffset + i] = white;
                    }
                }

                for (int ch = 0; ch < 8; ch++)
                {
                    var dstUv = uvs[ch];
                    if (dstUv == null) continue;
                    if (ch == 1 && cand.BakeLightmapUV)
                    {
                        var srcUv = src.m_UVs[1] ?? src.m_UVs[0];
                        var st = mr.lightmapScaleOffset;
                        float sx = st.x, sy = st.y, ox = st.z, oy = st.w;
                        int srcLen = srcUv != null ? Math.Min(srcUv.Length, vCount) : 0;
                        fixed (Vector4* pSrcUv = srcUv)
                        fixed (Vector4* pDstUv = dstUv)
                        {
                            Vector4* dstPtr = pDstUv + vertexOffset;
                            for (int i = 0; i < srcLen; i++)
                            {
                                Vector4 u = pSrcUv[i];
                                dstPtr[i] = new Vector4(u.x * sx + ox, u.y * sy + oy, u.z, u.w);
                            }
                            if (srcLen < vCount)
                            {
                                var fallbackUv = new Vector4(ox, oy, 0f, 0f);
                                for (int i = srcLen; i < vCount; i++)
                                    dstPtr[i] = fallbackUv;
                            }
                        }
                    }
                    else
                    {
                        var srcUv = src.m_UVs[ch];
                        if (srcUv != null && srcUv.Length >= vCount)
                            Array.Copy(srcUv, 0, dstUv, vertexOffset, vCount);
                        else if (srcUv != null)
                            Array.Copy(srcUv, 0, dstUv, vertexOffset, srcUv.Length);
                    }
                }

                int srcSubs = src.m_SubMeshes.Count;
                var mats = mr.m_Materials;
                var worldCenter = localToRoot.MultiplyPoint3x4(src.bounds.center);
                uint spatialKey = SpatialMortonKey(worldCenter);
                for (int s = 0; s < srcSubs; s++)
                {
                    var srcSub = src.m_SubMeshes[s];
                    var srcIdx = srcSub.Indices;
                    int idxLen = srcIdx != null ? srcIdx.Length : 0;
                    int delta = srcSub.BaseVertex + vertexOffset;
                    var dstIdx = idxLen > 0 ? new int[idxLen] : Array.Empty<int>();
                    if (idxLen > 0)
                    {
                        fixed (int* pSrcIdx = srcIdx)
                        fixed (int* pDstIdx = dstIdx)
                        {
                            if (mirrored)
                            {
                                int triEnd = (idxLen / 3) * 3;
                                for (int t = 0; t < triEnd; t += 3)
                                {
                                    pDstIdx[t] = pSrcIdx[t] + delta;
                                    pDstIdx[t + 1] = pSrcIdx[t + 2] + delta;
                                    pDstIdx[t + 2] = pSrcIdx[t + 1] + delta;
                                }
                                for (int t = triEnd; t < idxLen; t++)
                                    pDstIdx[t] = pSrcIdx[t] + delta;
                            }
                            else
                            {
                                for (int t = 0; t < idxLen; t++)
                                    pDstIdx[t] = pSrcIdx[t] + delta;
                            }
                        }
                    }
                    var mat = mats != null && s < mats.Length ? mats[s] : null;
                    submeshEntries.Add(new SubmeshEntry
                    {
                        CandidateIndex = cIdx,
                        LocalSubMesh = s,
                        MaterialId = mat != null ? mat.GetInstanceID() : 0,
                        LightmapIndex = cand.LightmapIndex,
                        SpatialKey = spatialKey,
                        SubMesh = new Mesh.SubMesh
                        {
                            Indices = dstIdx,
                            Topology = MeshTopology.Triangles,
                            BaseVertex = 0,
                            FirstVertex = vertexOffset,
                            VertexCount = vCount,
                        },
                    });
                }

                vertexOffset += vCount;
            }

            // Pack submeshes into the combined index buffer grouped by (MaterialId, LightmapIndex,
            // SpatialKey) so even multi-material static objects share contiguous index ranges per
            // material and spatially adjacent geometry survives frustum culling together.
            submeshEntries.Sort((a, b) =>
            {
                int c = a.MaterialId.CompareTo(b.MaterialId);
                if (c != 0) return c;
                c = a.LightmapIndex.CompareTo(b.LightmapIndex);
                if (c != 0) return c;
                c = a.SpatialKey.CompareTo(b.SpatialKey);
                if (c != 0) return c;
                c = a.CandidateIndex.CompareTo(b.CandidateIndex);
                return c != 0 ? c : a.LocalSubMesh.CompareTo(b.LocalSubMesh);
            });

            var firstSubMeshes = new int[count];
            var subMeshCounts = new int[count];
            var subMeshMaps = new int[count][];
            for (int cIdx = 0; cIdx < count; cIdx++)
            {
                int srcSubs = list[start + cIdx].SourceMesh.m_SubMeshes.Count;
                subMeshCounts[cIdx] = srcSubs;
                if (srcSubs > 1) subMeshMaps[cIdx] = new int[srcSubs];
            }
            for (int sIdx = 0; sIdx < submeshEntries.Count; sIdx++)
            {
                var entry = submeshEntries[sIdx];
                combined.m_SubMeshes.Add(entry.SubMesh);
                if (entry.LocalSubMesh == 0) firstSubMeshes[entry.CandidateIndex] = sIdx;
                if (subMeshMaps[entry.CandidateIndex] is { } map)
                    map[entry.LocalSubMesh] = sIdx;
            }

            combined.m_Vertices = positions;
            combined.m_Normals = normals;
            combined.m_Tangents = tangents;
            combined.m_Colors = colors;
            for (int ch = 0; ch < 8; ch++)
            {
                combined.m_UVs[ch] = uvs[ch];
                combined.m_UVDimensions[ch] = uvDims[ch];
            }
            combined.m_DeferredModel = false;
            combined.m_ModelGuid = null;
            combined.m_DeferredVertexCount = 0;
            combined.m_DeferredChannels = 0;
            combined.ClearReleasedCpuState();
            combined.m_Dirty = true;
            var combinedBounds = new Bounds();
            if (minX <= maxX && minY <= maxY && minZ <= maxZ)
                combinedBounds.SetMinMax(new Vector3(minX, minY, minZ), new Vector3(maxX, maxY, maxZ));
            combined.SetCanvasTransformedBounds(combinedBounds);

            if (trackSceneCombined && ProjectInfo.IsStandalonePlayer && Native.IsReady)
                combined.UploadMeshData(markNoLongerReadable: true);

            SceneCombinedEntry sceneEntry = null;
            if (trackSceneCombined)
            {
                sceneEntry = new SceneCombinedEntry
                {
                    Mesh = combined,
                    Scene = sceneHandle,
                    LiveRenderers = 0,
                };
                s_SceneCombinedMeshes.Add(sceneEntry);
            }

            for (int cIdx = 0; cIdx < count; cIdx++)
            {
                var cand = list[start + cIdx];
                var mr = cand.Renderer;
                mr.m_StaticBatchLocalBounds = cand.SourceMesh.bounds;
                mr.m_StaticBatchLocal = localMatrices[cIdx];
                mr.m_StaticBatchRoot = root;
                mr.m_StaticBatchCombinedMesh = combined;
                mr.m_StaticBatchSceneEntry = sceneEntry;
                if (sceneEntry != null) sceneEntry.LiveRenderers++;
                mr.m_StaticBatchFirstSubMesh = firstSubMeshes[cIdx];
                mr.m_StaticBatchSubMeshCount = subMeshCounts[cIdx];
                mr.m_StaticBatchSubMeshes = subMeshMaps[cIdx];
                mr.m_StaticBatchBakedLightmapST = cand.BakeLightmapUV;
                mr.m_StaticBatched = true;
                cand.Filter.m_Mesh = combined;
                combined.m_UsedByMeshFilter = true;
                mr.InvalidateCachedMeshFilter();
                mr.Dirty();
            }
        }

        struct SubmeshEntry
        {
            internal int CandidateIndex;
            internal int LocalSubMesh;
            internal int MaterialId;
            internal int LightmapIndex;
            internal uint SpatialKey;
            internal Mesh.SubMesh SubMesh;
        }

        static uint SpatialMortonKey(Vector3 p)
        {
            // Quantize to 4m cells centered around origin (10 bits per axis -> 30-bit Morton code).
            uint x = (uint)Math.Clamp((int)MathF.Floor(p.x * 0.25f) + 512, 0, 1023);
            uint y = (uint)Math.Clamp((int)MathF.Floor(p.y * 0.25f) + 512, 0, 1023);
            uint z = (uint)Math.Clamp((int)MathF.Floor(p.z * 0.25f) + 512, 0, 1023);
            return ExpandBits10(x) | (ExpandBits10(z) << 1) | (ExpandBits10(y) << 2);
        }

        static uint ExpandBits10(uint v)
        {
            v = (v | (v << 16)) & 0x030000FFu;
            v = (v | (v << 8)) & 0x0300F00Fu;
            v = (v | (v << 4)) & 0x030C30C3u;
            v = (v | (v << 2)) & 0x09249249u;
            return v;
        }

        static float Determinant3(in Matrix4x4 m) =>
            m.m00 * (m.m11 * m.m22 - m.m12 * m.m21)
            - m.m01 * (m.m10 * m.m22 - m.m12 * m.m20)
            + m.m02 * (m.m10 * m.m21 - m.m11 * m.m20);

        static bool TryInverseTranspose3x3(in Matrix4x4 m, float det, out Matrix4x4 invT)
        {
            if (MathF.Abs(det) <= 1e-12f || float.IsNaN(det) || float.IsInfinity(det))
            {
                invT = default;
                return false;
            }
            float invDet = 1f / det;
            invT = default;
            invT.m00 = (m.m11 * m.m22 - m.m12 * m.m21) * invDet;
            invT.m01 = (m.m12 * m.m20 - m.m10 * m.m22) * invDet;
            invT.m02 = (m.m10 * m.m21 - m.m11 * m.m20) * invDet;
            invT.m10 = (m.m02 * m.m21 - m.m01 * m.m22) * invDet;
            invT.m11 = (m.m00 * m.m22 - m.m02 * m.m20) * invDet;
            invT.m12 = (m.m01 * m.m20 - m.m00 * m.m21) * invDet;
            invT.m20 = (m.m01 * m.m12 - m.m02 * m.m11) * invDet;
            invT.m21 = (m.m02 * m.m10 - m.m00 * m.m12) * invDet;
            invT.m22 = (m.m00 * m.m11 - m.m01 * m.m10) * invDet;
            return true;
        }

        static bool CanAutoInstanceMaterial(Material mat) =>
            mat != null && !mat.m_Destroyed && mat.enableInstancing
            && mat.shader != null && !mat.shader.m_Destroyed && mat.shader.SupportsInstancingFast();

        static bool HasDisableBatchingMaterial(Material[] mats)
        {
            if (mats == null) return false;
            for (int i = 0; i < mats.Length; i++)
            {
                var mat = mats[i];
                if (mat == null || mat.m_Destroyed) continue;
                if (string.Equals(mat.SilentSubShaderTag("DisableBatching"), "True", StringComparison.OrdinalIgnoreCase))
                    return true;
            }
            return false;
        }

        /// <summary>A mesh's vertex channels as bits (same layout criteria as Unity's static
        /// batcher; encodes UV dimensions 1..4 as 0..3 in two bits per channel).</summary>
        static int Channels(Mesh mesh)
        {
            int bits = 0;
            if (mesh.vertexCount == 0) return bits;
            if (mesh.HasVertexAttribute(VertexAttribute.Normal)) bits |= 1;
            if (mesh.HasVertexAttribute(VertexAttribute.Tangent)) bits |= 2;
            if (mesh.HasVertexAttribute(VertexAttribute.Color)) bits |= 4;
            for (int i = 0; i < 8; i++)
            {
                if (!mesh.HasVertexAttribute(VertexAttribute.TexCoord0 + i)) continue;
                int dimMinus1 = Math.Clamp(mesh.m_UVDimensions[i], 1, 4) - 1;
                bits |= (8 << i) | (dimMinus1 << (16 + 2 * i));
            }
            return bits;
        }
    }
}
