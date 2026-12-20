using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    // The heightmap drawn as the Editor draws a terrain without instancing (matches the Unity
    // 6000.0.71f1 Editor, tests/projects/terrainlod): a quadtree of patches, each node of level l
    // covering 16 × 2^l cells with 17 × 17 vertices every 2^l samples (level 0 the finest, the
    // root covering the whole heightmap). Each node knows its largest height error: how far the
    // samples it covers lie from the bilinear surface of its vertices. Per camera a node is drawn
    // whole when its error, seen from the camera, stays under the pixel error (perspective: the
    // error × the viewport's height / (2 × tan(fov / 2) × pixelError) is less than the node's
    // distance; orthographic: the error × the viewport's height / (2 × orthographic size) is less
    // than the pixel error), when it is at heightmapMaximumLOD's level, or when it is outside the
    // view; else its four children are considered. heightmapMinimumLODSimplification keeps that
    // many of the coarsest levels split. Drawn neighbours then differ by one level at most, across
    // connected tiles too (the terrain's neighbours of the same heightmap resolution and size), and
    // a node's edge next to a coarser one keeps only its even vertices, so the edges meet.
    internal sealed partial class TerrainRenderer
    {
        const int PatchCells = TerrainData.PatchHeights.Cells, PatchVertices = PatchCells + 1;
        internal const byte Hidden = 0, Split = 1, Drawn = 2;
        /// Soft cap on retained non-instanced fallback patch meshes per terrain tile before
        /// evicting patches not drawn in the current collection pass.
        internal const int MaxCachedFallbackPatchMeshes = 512;

        /// <summary>The quadtree of one heightmap: per level (0 the finest) its nodes row by row,
        /// and, while a camera's levels are worked out, the neighbouring tiles' trees.</summary>
        internal sealed class PatchTree
        {
            internal int Levels;
            internal float[][] Error;
            internal Bounds[][] Bounds;
            internal byte[][] State;
            /// <summary>Monotonically incremented whenever any node's <see cref="State"/> changes.</summary>
            internal int StateVersion;
            /// <summary>A node's mesh per edge mask, made when first drawn so.</summary>
            internal readonly Dictionary<long, Mesh> Meshes = new Dictionary<long, Mesh>();
            /// <summary>Last collection stamp when each fallback patch mesh was used, for bounded eviction.</summary>
            internal readonly Dictionary<long, int> MeshUseStamp = new Dictionary<long, int>();
            internal int MeshUseClock;
            /// <summary>Cached per-patch instancing property dictionary keyed by (level, z, x).</summary>
            internal readonly Dictionary<long, Dictionary<int, object>> InstanceProperties = new Dictionary<long, Dictionary<int, object>>();
            /// <summary>The connected tiles: x - 1, x + 1, z + 1, z - 1.</summary>
            internal readonly PatchTree[] Neighbours = new PatchTree[4];

            internal int Side(int level) => 1 << (Levels - level);
        }

        struct CachedPatch
        {
            internal Mesh Mesh;
            internal ulong MeshHandle;
            internal long Triangles;
            internal long Vertices;
            internal Dictionary<int, object> Properties;
            internal bool Near;
            internal bool Instanced;
        }

        struct PreparedSlot
        {
            internal Material Material;
            internal int Queue;
            internal bool Kept;
            internal bool PreFiltered;
        }

        readonly List<CachedPatch> m_CachedPatches = new List<CachedPatch>();
        PreparedSlot[] m_PreparedSlots = new PreparedSlot[4];
        bool m_CachedPatchesValid;
        PatchTree m_CachedPatchesTree;
        int m_CachedPatchesStateVersion;
        PatchTree m_CachedNeighbour0, m_CachedNeighbour1, m_CachedNeighbour2, m_CachedNeighbour3;
        int m_CachedNeighbourVer0, m_CachedNeighbourVer1, m_CachedNeighbourVer2, m_CachedNeighbourVer3;
        Vector3 m_CachedPatchesOrigin;
        Vector3 m_CachedPatchesCameraPos;
        float m_CachedPatchesBaseDist;
        bool m_CachedPatchesPassesInstanced;
        bool m_CachedPatchesBaseInstanced;

        PatchTree m_Patches;
        TerrainData m_PatchData;
        int m_PatchVersion = -1;
        int m_PatchOverrideVersion = -1;
        bool m_PatchWarned;
        /// <summary>What the drawn levels were worked out for: the camera, its frame, place, view
        /// and viewport.</summary>
        Camera m_LodCamera;
        int m_LodFrame = -1;
        Vector3 m_LodPosition;
        Matrix4x4 m_LodFrustum;
        float m_LodHeight;
        Vector3 m_LodSettings;
        /// <summary>The index lists of a patch per edge mask (bit 1: the x = 0 edge is whole, 2: x =
        /// 16, 4: z = 16, 8: z = 0; a cleared bit folds that edge's odd vertices onto even ones).</summary>
        static readonly int[][] s_PatchIndices = new int[16][];
        static readonly Mesh[] s_InstancedPatchMeshes = new Mesh[16];
        static readonly DrawSetup s_InstancedPatchSetup = new DrawSetup { Instances = 1, MeshInstance = 0, MeshInstanceCount = 1 };
        static readonly List<Terrain> s_Group = new List<Terrain>();
        /// <summary>The group update a tile last joined, so joining is a compare, not a search.</summary>
        static int s_GroupStamp;
        int m_GroupStamp;

        /// <summary>One compatible neighbouring tile's state relative to the owning tile, so common
        /// vertical translation reuses meshes and edits invalidate only the affected border.</summary>
        struct NeighborSlot : IEquatable<NeighborSlot>
        {
            internal Terrain Tile;
            internal TerrainData Data;
            internal int HeightsVersion;
            internal float RelativeY;

            internal static NeighborSlot Capture(TerrainData selfData, Terrain candidate, float selfOriginY)
            {
                if (!IsCompatibleNormalNeighbor(selfData, candidate, out var data)) return default;
                return new NeighborSlot
                {
                    Tile = candidate,
                    Data = data,
                    HeightsVersion = data.m_HeightsVersion,
                    RelativeY = candidate.GetPosition().y - selfOriginY,
                };
            }

            public bool Equals(NeighborSlot other) =>
                ReferenceEquals(Tile, other.Tile) && ReferenceEquals(Data, other.Data)
                && HeightsVersion == other.HeightsVersion && RelativeY == other.RelativeY;
        }

        /// <summary>Snapshot of the compatible neighbouring tiles' data, height versions and
        /// relative vertical offsets when patch meshes were last built.</summary>
        struct NeighborNormalStamp
        {
            internal NeighborSlot Left, Right, Top, Bottom;
            // Diagonal corners reached via left/right -> bottom/top when sampling border vertices.
            internal NeighborSlot LB, LT, RB, RT;

            internal static NeighborNormalStamp Capture(Terrain terrain, TerrainData selfData, float selfOriginY)
            {
                var l = terrain.leftNeighbor;
                var r = terrain.rightNeighbor;
                var t = terrain.topNeighbor;
                var b = terrain.bottomNeighbor;
                var left = NeighborSlot.Capture(selfData, l, selfOriginY);
                var right = NeighborSlot.Capture(selfData, r, selfOriginY);
                var top = NeighborSlot.Capture(selfData, t, selfOriginY);
                var bottom = NeighborSlot.Capture(selfData, b, selfOriginY);
                return new NeighborNormalStamp
                {
                    Left = left,
                    Right = right,
                    Top = top,
                    Bottom = bottom,
                    LB = left.Tile != null ? NeighborSlot.Capture(left.Data, left.Tile.bottomNeighbor, selfOriginY) : default,
                    LT = left.Tile != null ? NeighborSlot.Capture(left.Data, left.Tile.topNeighbor, selfOriginY) : default,
                    RB = right.Tile != null ? NeighborSlot.Capture(right.Data, right.Tile.bottomNeighbor, selfOriginY) : default,
                    RT = right.Tile != null ? NeighborSlot.Capture(right.Data, right.Tile.topNeighbor, selfOriginY) : default,
                };
            }
        }

        sealed class PatchStampComparer : IComparer<long>
        {
            internal Dictionary<long, int> Stamps;

            public int Compare(long a, long b)
            {
                int sa = Stamps != null && Stamps.TryGetValue(a, out int va) ? va : int.MinValue;
                int sb = Stamps != null && Stamps.TryGetValue(b, out int vb) ? vb : int.MinValue;
                return sa.CompareTo(sb);
            }
        }

        static readonly List<long> s_StalePatchKeys = new List<long>();
        static readonly PatchStampComparer s_PatchStampComparer = new PatchStampComparer();
        NeighborNormalStamp m_NeighborNormalStamp;

        static void InvalidateBorderPatchMeshes(
            PatchTree tree,
            bool left, bool right, bool top, bool bottom,
            bool lb, bool lt, bool rb, bool rt)
        {
            if (tree.Meshes.Count == 0) return;
            s_StalePatchKeys.Clear();
            foreach (var key in tree.Meshes.Keys)
            {
                long packed = key >> 4;
                int x = (int)(packed & 0xFFFFFL);
                int z = (int)((packed >> 20) & 0xFFFFFL);
                int level = (int)(packed >> 40);
                int last = tree.Side(level) - 1;
                if ((left && x == 0) || (right && x == last)
                    || (bottom && z == 0) || (top && z == last)
                    || (lb && x == 0 && z == 0) || (lt && x == 0 && z == last)
                    || (rb && x == last && z == 0) || (rt && x == last && z == last))
                    s_StalePatchKeys.Add(key);
            }
            for (int i = 0; i < s_StalePatchKeys.Count; i++)
            {
                long key = s_StalePatchKeys[i];
                DestroyImmediate(tree.Meshes[key]);
                tree.Meshes.Remove(key);
                tree.MeshUseStamp.Remove(key);
            }
            s_StalePatchKeys.Clear();
        }

        static void TrimUnusedFallbackPatchMeshes(PatchTree tree, int activeStamp)
        {
            if (tree.Meshes.Count <= MaxCachedFallbackPatchMeshes) return;
            s_StalePatchKeys.Clear();
            foreach (var kv in tree.Meshes)
            {
                if (!tree.MeshUseStamp.TryGetValue(kv.Key, out int used) || used != activeStamp)
                    s_StalePatchKeys.Add(kv.Key);
            }
            int excess = tree.Meshes.Count - MaxCachedFallbackPatchMeshes;
            if (s_StalePatchKeys.Count > excess)
            {
                s_PatchStampComparer.Stamps = tree.MeshUseStamp;
                try
                {
                    s_StalePatchKeys.Sort(s_PatchStampComparer);
                }
                finally
                {
                    s_PatchStampComparer.Stamps = null;
                }
            }
            int removeCount = Math.Min(excess, s_StalePatchKeys.Count);
            for (int i = 0; i < removeCount; i++)
            {
                long key = s_StalePatchKeys[i];
                if (tree.Meshes.TryGetValue(key, out var stale) && stale != null)
                    DestroyImmediate(stale);
                tree.Meshes.Remove(key);
                tree.MeshUseStamp.Remove(key);
            }
            s_StalePatchKeys.Clear();
        }

        void CollectPatches(Terrain terrain, TerrainData data, FrameBuilder.CameraContext camera, List<FrameBuilder.DrawItem> into)
        {
            // Prepare terrain materials once for the entire terrain (instead of once per patch)
            // and skip the quadtree traversal completely when the active renderer list drops all of them.
            var drawMaterials = m_DrawMaterials;
            int passCount = m_Passes.Length;
            int totalSlots = drawMaterials.Length;
            if (totalSlots == 0) return;
            if (m_PreparedSlots.Length < totalSlots) m_PreparedSlots = new PreparedSlot[totalSlots];
            bool filterList = FrameBuilder.HasActiveListFilter;
            bool anySplatKept = false;
            bool baseKept = false;
            for (int s = 0; s < totalSlots; s++)
            {
                var raw = drawMaterials[s];
                bool rawLive = raw is not null && !raw.m_Destroyed;
                FrameBuilder.CameraContext.MaterialListMatch rawMatch = default;
                if (filterList && rawLive && FrameBuilder.TryMatchActiveListMaterial(raw, out rawMatch) && rawMatch.Outside)
                {
                    m_PreparedSlots[s] = default;
                    continue;
                }
                var material = DrawnMaterial(s, raw);
                if (material == null) material = Material.Error;
                int queue;
                bool preFiltered = false;
                if (filterList)
                {
                    if (!rawLive)
                    {
                        if (FrameBuilder.TryMatchActiveListMaterial(material, out var fbMatch) && fbMatch.Outside)
                        {
                            m_PreparedSlots[s] = default;
                            continue;
                        }
                        queue = fbMatch.Queue;
                        preFiltered = !fbMatch.HasDisabledPasses;
                    }
                    else
                    {
                        queue = ReferenceEquals(material, raw) ? rawMatch.Queue : material.renderQueue;
                        preFiltered = ReferenceEquals(material, raw) && !rawMatch.HasDisabledPasses;
                    }
                }
                else
                {
                    queue = material.renderQueue;
                }
                m_PreparedSlots[s] = new PreparedSlot { Material = material, Queue = queue, Kept = true, PreFiltered = preFiltered };
                if (s < passCount) anySplatKept = true;
                else baseKept = true;
            }
            if (!anySplatKept && !baseKept) return;

            var tree = PatchesOf(data);
            if (tree == null) return;
            float height = camera.Viewport.height > 0f ? camera.Viewport.height : Screen.height;
            var frustum = camera.Projection * camera.View;
            if (!LodCurrent(camera.Camera, camera.Position, frustum, height, Settings(terrain)))
                UpdateGroupLod(terrain, camera, frustum, height);
            var origin = terrain.GetPosition();
            var stamp = NeighborNormalStamp.Capture(terrain, data, origin.y);
            bool leftChanged = !m_NeighborNormalStamp.Left.Equals(stamp.Left);
            bool rightChanged = !m_NeighborNormalStamp.Right.Equals(stamp.Right);
            bool topChanged = !m_NeighborNormalStamp.Top.Equals(stamp.Top);
            bool bottomChanged = !m_NeighborNormalStamp.Bottom.Equals(stamp.Bottom);
            bool lbChanged = !m_NeighborNormalStamp.LB.Equals(stamp.LB);
            bool ltChanged = !m_NeighborNormalStamp.LT.Equals(stamp.LT);
            bool rbChanged = !m_NeighborNormalStamp.RB.Equals(stamp.RB);
            bool rtChanged = !m_NeighborNormalStamp.RT.Equals(stamp.RT);
            bool borderChanged = leftChanged || rightChanged || topChanged || bottomChanged || lbChanged || ltChanged || rbChanged || rtChanged;
            if (borderChanged)
            {
                m_NeighborNormalStamp = stamp;
                InvalidateBorderPatchMeshes(tree, leftChanged, rightChanged, topChanged, bottomChanged, lbChanged, ltChanged, rbChanged, rtChanged);
                m_CachedPatchesValid = false;
            }
            float baseDist = SqrBaseMapDistance(camera.Orthographic, m_BaseMaterial != null, terrain.basemapDistance);
            var n0 = tree.Neighbours[0];
            var n1 = tree.Neighbours[1];
            var n2 = tree.Neighbours[2];
            var n3 = tree.Neighbours[3];
            int nv0 = n0 != null ? n0.StateVersion : 0;
            int nv1 = n1 != null ? n1.StateVersion : 0;
            int nv2 = n2 != null ? n2.StateVersion : 0;
            int nv3 = n3 != null ? n3.StateVersion : 0;
            if (!m_CachedPatchesValid
                || !ReferenceEquals(m_CachedPatchesTree, tree)
                || m_CachedPatchesStateVersion != tree.StateVersion
                || !ReferenceEquals(m_CachedNeighbour0, n0) || m_CachedNeighbourVer0 != nv0
                || !ReferenceEquals(m_CachedNeighbour1, n1) || m_CachedNeighbourVer1 != nv1
                || !ReferenceEquals(m_CachedNeighbour2, n2) || m_CachedNeighbourVer2 != nv2
                || !ReferenceEquals(m_CachedNeighbour3, n3) || m_CachedNeighbourVer3 != nv3
                || !FloatBits.Same(m_CachedPatchesOrigin, origin)
                || !FloatBits.Same(m_CachedPatchesCameraPos, camera.Position)
                || !FloatBits.Same(m_CachedPatchesBaseDist, baseDist)
                || m_CachedPatchesPassesInstanced != m_PassesInstanced
                || m_CachedPatchesBaseInstanced != m_BaseInstanced)
            {
                m_CachedPatches.Clear();
                int useStamp = ++tree.MeshUseClock;
                var patches = new PatchDraw
                {
                    Tree = tree, Terrain = terrain, Data = data, Origin = origin, Model = Matrix4x4.Translate(origin),
                    BaseDistance = baseDist,
                    PassesInstanced = m_PassesInstanced,
                    BaseInstanced = m_BaseInstanced,
                };
                CollectNodeToCache(ref patches, tree.Levels, 0, 0, camera);
                TrimUnusedFallbackPatchMeshes(tree, useStamp);
                m_CachedPatchesValid = true;
                m_CachedPatchesTree = tree;
                m_CachedPatchesStateVersion = tree.StateVersion;
                m_CachedNeighbour0 = n0; m_CachedNeighbourVer0 = nv0;
                m_CachedNeighbour1 = n1; m_CachedNeighbourVer1 = nv1;
                m_CachedNeighbour2 = n2; m_CachedNeighbourVer2 = nv2;
                m_CachedNeighbour3 = n3; m_CachedNeighbourVer3 = nv3;
                m_CachedPatchesOrigin = origin;
                m_CachedPatchesCameraPos = camera.Position;
                m_CachedPatchesBaseDist = baseDist;
                m_CachedPatchesPassesInstanced = m_PassesInstanced;
                m_CachedPatchesBaseInstanced = m_BaseInstanced;
            }
            if (m_CachedPatches.Count == 0) return;

            var model = Matrix4x4.Translate(origin);
            float distance = FrameBuilder.Distance(camera, BoundsFast.center);
            var groups = FrameBuilder.GroupsOf(this, camera);
            int sortingLayer = SortingLayer.GetLayerValueFromID(m_SortingLayerID);
            int sortingOrder = m_SortingOrder;
            var cachedSpan = CollectionsMarshal.AsSpan(m_CachedPatches);
            bool hasBaseSlot = passCount < totalSlots && m_PreparedSlots[passCount].Kept;
            for (int p = 0; p < cachedSpan.Length; p++)
            {
                ref var patch = ref cachedSpan[p];
                if (patch.Near)
                {
                    if (!anySplatKept) continue;
                    if (patch.Mesh.m_Dirty)
                    {
                        patch.MeshHandle = patch.Mesh.Sync();
                        Unbound.Runtime.Profiling.RenderStats.MeasureMesh(patch.Mesh, 0, 1, out patch.Triangles, out patch.Vertices);
                    }
                    var setup = patch.Instanced ? s_InstancedPatchSetup : (DrawSetup?)null;
                    for (int s = 0; s < passCount; s++)
                    {
                        ref readonly var slot = ref m_PreparedSlots[s];
                        if (!slot.Kept) continue;
                        ref var dst = ref FrameBuilder.ReserveDrawItem(into);
                        dst.Mesh = patch.MeshHandle;
                        dst.Submesh = 0;
                        dst.Triangles = patch.Triangles;
                        dst.Vertices = patch.Vertices;
                        dst.Material = slot.Material;
                        dst.Model = model;
                        dst.Color = Color.white;
                        dst.Queue = slot.Queue;
                        dst.SortingLayer = sortingLayer;
                        dst.SortingOrder = sortingOrder;
                        dst.Distance = distance;
                        dst.Sequence = FrameBuilder.NextSequence();
                        dst.Groups = groups;
                        dst.Renderer = this;
                        dst.Properties = patch.Properties;
                        dst.Setup = setup;
                        dst.PreFiltered = slot.PreFiltered;
                    }
                }
                else if (hasBaseSlot)
                {
                    if (patch.Mesh.m_Dirty)
                    {
                        patch.MeshHandle = patch.Mesh.Sync();
                        Unbound.Runtime.Profiling.RenderStats.MeasureMesh(patch.Mesh, 0, 1, out patch.Triangles, out patch.Vertices);
                    }
                    ref readonly var slot = ref m_PreparedSlots[passCount];
                    ref var dst = ref FrameBuilder.ReserveDrawItem(into);
                    dst.Mesh = patch.MeshHandle;
                    dst.Submesh = 0;
                    dst.Triangles = patch.Triangles;
                    dst.Vertices = patch.Vertices;
                    dst.Material = slot.Material;
                    dst.Model = model;
                    dst.Color = Color.white;
                    dst.Queue = slot.Queue;
                    dst.SortingLayer = sortingLayer;
                    dst.SortingOrder = sortingOrder;
                    dst.Distance = distance;
                    dst.Sequence = FrameBuilder.NextSequence();
                    dst.Groups = groups;
                    dst.Renderer = this;
                    dst.Properties = patch.Properties;
                    dst.Setup = patch.Instanced ? s_InstancedPatchSetup : (DrawSetup?)null;
                    dst.PreFiltered = slot.PreFiltered;
                }
            }
        }

        /// <summary>The squared distance from which patches take the base map: none in orthographic
        /// views or without a base map.</summary>
        internal static float SqrBaseMapDistance(bool orthographic, bool baseMap, float basemapDistance) =>
            orthographic || !baseMap ? float.PositiveInfinity : basemapDistance * basemapDistance;

        /// <summary>Whether a patch draws the splat passes: its bounds' nearest point is closer to
        /// the camera than the base map distance.</summary>
        internal static bool DrawsSplats(Bounds worldBounds, Vector3 camera, float sqrBaseMapDistance) =>
            worldBounds.SqrDistanceUnchecked(camera) < sqrBaseMapDistance;

        struct PatchDraw
        {
            internal PatchTree Tree;
            internal Terrain Terrain;
            internal TerrainData Data;
            internal Vector3 Origin;
            internal Matrix4x4 Model;
            internal float BaseDistance;
            internal bool PassesInstanced;
            internal bool BaseInstanced;
        }

        /// <summary>Flattens the drawn nodes under a node into <see cref="m_CachedPatches"/>,
        /// walking down only through split ones.</summary>
        void CollectNodeToCache(ref PatchDraw patches, int level, int x, int z, FrameBuilder.CameraContext camera)
        {
            var tree = patches.Tree;
            int index = z * tree.Side(level) + x;
            byte state = tree.State[level][index];
            if (state == Drawn)
            {
                var bounds = tree.Bounds[level][index];
                bounds.center += patches.Origin;
                bool near = DrawsSplats(bounds, camera.Position, patches.BaseDistance);
                int mask = EdgeMask(tree, level, x, z);
                bool instanced = near ? patches.PassesInstanced : patches.BaseInstanced;
                Mesh mesh;
                Dictionary<int, object> props;
                if (instanced)
                {
                    mesh = InstancedPatchMesh(mask);
                    props = PatchInstanceProperties(tree, level, x, z);
                }
                else
                {
                    mesh = PatchMesh(tree, patches.Terrain, patches.Data, level, x, z, mask);
                    props = null;
                }
                ulong handle = mesh.Sync();
                Unbound.Runtime.Profiling.RenderStats.MeasureMesh(mesh, 0, 1, out long tris, out long verts);
                m_CachedPatches.Add(new CachedPatch
                {
                    Mesh = mesh,
                    MeshHandle = handle,
                    Triangles = tris,
                    Vertices = verts,
                    Properties = props,
                    Near = near,
                    Instanced = instanced,
                });
            }
            else if (state == Split)
                for (int c = 0; c < 4; c++) CollectNodeToCache(ref patches, level - 1, x * 2 + (c & 1), z * 2 + (c >> 1), camera);
        }

        bool LodCurrent(Camera camera, Vector3 position, Matrix4x4 frustum, float height, Vector3 settings) =>
            m_LodCamera == camera && m_LodFrame == Time.frameCount && m_LodPosition == position && m_LodFrustum == frustum && m_LodHeight == height
            && m_LodSettings == settings;

        static Vector3 Settings(Terrain terrain) => new Vector3(terrain.heightmapPixelError, terrain.heightmapMaximumLOD, terrain.heightmapMinimumLODSimplification);

        /// <summary>Works out the drawn levels of the terrain and its connected tiles for the camera:
        /// each tile's own choice, then the one-level limit across all of them.</summary>
        internal static void UpdateGroupLod(Terrain terrain, FrameBuilder.CameraContext camera, Matrix4x4 frustum, float height)
        {
            var group = s_Group;
            group.Clear();
            group.Add(terrain);
            int stamp = ++s_GroupStamp;
            terrain.Renderer.m_GroupStamp = stamp;
            for (int i = 0; i < group.Count; i++)
            {
                var tile = group[i];
                var tileTree = tile.Renderer.PatchesOf(tile.terrainData);
                for (int d = 0; d < 4; d++)
                {
                    var neighbour = d == 0 ? tile.leftNeighbor : d == 1 ? tile.rightNeighbor : d == 2 ? tile.topNeighbor : tile.bottomNeighbor;
                    PatchTree neighbourTree = null;
                    if (neighbour != null && neighbour.Renderer != null && neighbour.terrainData != null && neighbour.drawHeightmap
                        && neighbour.terrainData.heightmapResolution == tile.terrainData.heightmapResolution && neighbour.terrainData.size == tile.terrainData.size)
                    {
                        neighbourTree = neighbour.Renderer.PatchesOf(neighbour.terrainData);
                        if (neighbourTree != null && neighbour.Renderer.m_GroupStamp != stamp)
                        {
                            neighbour.Renderer.m_GroupStamp = stamp;
                            group.Add(neighbour);
                        }
                    }
                    if (tileTree != null) tileTree.Neighbours[d] = neighbourTree;
                }
            }
            foreach (var tile in group)
            {
                var renderer = tile.Renderer;
                if (renderer.m_Patches == null) continue;
                UpdateLod(tile, renderer.m_Patches, camera.Position, frustum, camera.Orthographic, Factor(tile, camera, height), false);
                renderer.m_LodCamera = camera.Camera;
                renderer.m_LodFrame = Time.frameCount;
                renderer.m_LodPosition = camera.Position;
                renderer.m_LodFrustum = frustum;
                renderer.m_LodHeight = height;
                renderer.m_LodSettings = Settings(tile);
            }
            foreach (var tile in group)
                if (tile.Renderer.m_Patches is PatchTree t) Enforce(t, t.Levels, 0, 0);
            group.Clear();
        }

        /// <summary>The factor that turns a node's height error into the distance (perspective) or
        /// the pixels (orthographic) the pixel error compares it with.</summary>
        static float Factor(Terrain terrain, FrameBuilder.CameraContext camera, float height)
        {
            if (camera.Orthographic)
            {
                float size = camera.Camera != null ? camera.Camera.orthographicSize : 5f;
                return height / (size + size);
            }
            float fov = camera.Camera != null ? camera.Camera.fieldOfView : 60f;
            float tangent = Math.Abs((float)Math.Tan(fov * 0.5f / 360f * (2f * Mathf.PI)));
            float pixelError = terrain.heightmapPixelError;
            return 1f / tangent / ((pixelError + pixelError) / height);
        }

        /// <summary>Which nodes of one tile the camera draws (their state); with enforce, the
        /// one-level limit within the tile too.</summary>
        internal static void UpdateLod(Terrain terrain, PatchTree tree, Vector3 camera, Matrix4x4 frustum, bool orthographic, float factor, bool enforce = true)
        {
            int levels = tree.Levels;
            var lod = new Lod
            {
                Tree = tree,
                Origin = terrain.GetPosition(),
                Camera = camera,
                Frustum = frustum,
                Orthographic = orthographic,
                Factor = factor,
                PixelError = terrain.heightmapPixelError,
                Finest = Mathf.Clamp(terrain.heightmapMaximumLOD, 0, levels),
                Coarsest = Mathf.Clamp(levels - terrain.heightmapMinimumLODSimplification, 0, levels),
            };
            Calculate(ref lod, levels, 0, 0);
            tree.StateVersion++;
            if (enforce) Enforce(tree, levels, 0, 0);
        }

        struct Lod
        {
            internal PatchTree Tree;
            internal Vector3 Origin, Camera;
            internal Matrix4x4 Frustum;
            internal bool Orthographic;
            internal float Factor, PixelError;
            internal int Finest, Coarsest;
        }

        static void Calculate(ref Lod lod, int level, int x, int z)
        {
            var tree = lod.Tree;
            int side = tree.Side(level), index = z * side + x;
            float error = tree.Error[level][index];
            var bounds = tree.Bounds[level][index];
            bounds.center += lod.Origin;
            bool whole;
            if (lod.Orthographic)
                whole = !(lod.PixelError <= error * lod.Factor) || level == lod.Finest;
            else
            {
                float seen = lod.Factor * error;
                whole = seen * seen < bounds.SqrDistanceUnchecked(lod.Camera) || level == lod.Finest;
            }
            bool outside = !whole && !FrameBuilder.InFrustum(lod.Frustum, bounds);
            if (((whole || outside) && level <= lod.Coarsest) || level == 0)
            {
                tree.State[level][index] = Drawn;
                HideBelow(tree, level, x, z);
                return;
            }
            tree.State[level][index] = Split;
            for (int c = 0; c < 4; c++) Calculate(ref lod, level - 1, x * 2 + (c & 1), z * 2 + (c >> 1));
        }

        static void HideBelow(PatchTree tree, int level, int x, int z)
        {
            for (int l = level - 1, span = 2; l >= 0; l--, span *= 2)
            {
                int side = tree.Side(l);
                var state = tree.State[l];
                for (int zz = z * span; zz < (z + 1) * span; zz++)
                    for (int xx = x * span; xx < (x + 1) * span; xx++)
                        state[zz * side + xx] = Hidden;
            }
        }

        /// <summary>The node beside a node (d: x - 1, x + 1, z + 1, z - 1), in a connected tile past
        /// the edge; false past an unconnected edge.</summary>
        static bool Beside(ref PatchTree tree, int level, ref int x, ref int z, int d)
        {
            int side = tree.Side(level);
            x += d == 0 ? -1 : d == 1 ? 1 : 0;
            z += d == 2 ? 1 : d == 3 ? -1 : 0;
            if (x >= 0 && z >= 0 && x < side && z < side) return true;
            var neighbour = tree.Neighbours[d];
            if (neighbour == null || neighbour.Levels != tree.Levels) return false;
            tree = neighbour;
            x = (x + side) % side;
            z = (z + side) % side;
            return true;
        }

        /// <summary>A drawn node whose neighbour lies under a node two or more levels coarser
        /// splits that coarser node, so drawn neighbours differ by one level at most.</summary>
        static void Enforce(PatchTree tree, int level, int x, int z)
        {
            byte state = tree.State[level][z * tree.Side(level) + x];
            if (state == Split)
            {
                for (int c = 0; c < 4; c++) Enforce(tree, level - 1, x * 2 + (c & 1), z * 2 + (c >> 1));
                return;
            }
            if (state != Drawn || level >= tree.Levels) return;
            for (int d = 0; d < 4; d++)
            {
                var other = tree;
                int nx = x, nz = z;
                if (!Beside(ref other, level, ref nx, ref nz, d)) continue;
                if (other.State[level][nz * other.Side(level) + nx] != Hidden) continue;
                int px = nx / 2, pz = nz / 2;
                if (other.State[level + 1][pz * other.Side(level + 1) + px] == Hidden) SplitAbove(other, level + 1, px, pz);
            }
        }

        /// <summary>Makes the hidden node a drawn one by splitting its drawn ancestor down to it.</summary>
        static void SplitAbove(PatchTree tree, int level, int x, int z)
        {
            if (level >= tree.Levels) return;
            int px = x / 2, pz = z / 2, parentSide = tree.Side(level + 1);
            if (tree.State[level + 1][pz * parentSide + px] == Hidden) SplitAbove(tree, level + 1, px, pz);
            if (tree.State[level + 1][pz * parentSide + px] != Drawn) return;
            int side = tree.Side(level);
            for (int c = 0; c < 4; c++)
            {
                int cx = px * 2 + (c & 1), cz = pz * 2 + (c >> 1);
                tree.State[level][cz * side + cx] = Drawn;
                HideBelow(tree, level, cx, cz);
            }
            tree.State[level + 1][pz * parentSide + px] = Split;
            tree.StateVersion++;
            for (int c = 0; c < 4; c++) Enforce(tree, level, px * 2 + (c & 1), pz * 2 + (c >> 1));
        }

        /// <summary>An edge is whole next to an unconnected border or a neighbour drawn at the same
        /// level or finer; else it follows the coarser neighbour.</summary>
        internal static int EdgeMask(PatchTree tree, int level, int x, int z)
        {
            int mask = 0;
            for (int d = 0; d < 4; d++)
            {
                var other = tree;
                int nx = x, nz = z;
                if (!Beside(ref other, level, ref nx, ref nz, d) || other.State[level][nz * other.Side(level) + nx] != Hidden)
                    mask |= 1 << d;
            }
            return mask;
        }

        internal PatchTree PatchesOf(TerrainData data)
        {
            if (m_PatchData == data && m_PatchVersion == data.m_HeightsVersion && m_PatchOverrideVersion == data.m_LodOverrideVersion) return m_Patches;
            DestroyPatches();
            m_PatchData = data;
            m_PatchVersion = data.m_HeightsVersion;
            m_PatchOverrideVersion = data.m_LodOverrideVersion;
            // Overrides replace the heightmap's own values, patch by patch in the getters' order
            // (TerrainData.OverrideMaximumHeightError / OverrideMinMaxPatchHeights).
            var errorOverride = data.ErrorOverride;
            var extentsOverride = data.ExtentsOverride;
            int flat = 0;
            var heights = data.Patches();
            if (heights == null)
            {
                if (!m_PatchWarned)
                    Warn($"terrain data '{data.name}' has a heightmap of {data.heightmapResolution} samples a side, not a power of two plus one from 17 on: it is not drawn.");
                m_PatchWarned = true;
                return null;
            }
            int levels = heights.Levels;
            var tree = new PatchTree
            {
                Levels = levels,
                Error = new float[levels + 1][],
                Bounds = new Bounds[levels + 1][],
                State = new byte[levels + 1][],
            };
            var scale = data.heightmapScale;
            float heightUnit = data.size.y / TerrainData.MaxHeight;
            for (int level = 0; level <= levels; level++)
            {
                int side = tree.Side(level), count = side * side, span = PatchCells << level;
                tree.Error[level] = new float[count];
                tree.Bounds[level] = new Bounds[count];
                tree.State[level] = new byte[count];
                for (int z = 0; z < side; z++)
                    for (int x = 0; x < side; x++)
                    {
                        int i = z * side + x, n = flat + i;
                        tree.Error[level][i] = errorOverride != null ? errorOverride[n] * data.size.y : heights.Error[level][i] * heightUnit;
                        float low = extentsOverride != null ? extentsOverride[n].min * data.size.y : heights.Low[level][i] * heightUnit;
                        float high = extentsOverride != null ? extentsOverride[n].max * data.size.y : heights.High[level][i] * heightUnit;
                        var bounds = new Bounds();
                        bounds.SetMinMax(new Vector3(x * span * scale.x, low, z * span * scale.z),
                            new Vector3((x + 1) * span * scale.x, high, (z + 1) * span * scale.z));
                        tree.Bounds[level][i] = bounds;
                    }
                flat += count;
            }
            return m_Patches = tree;
        }

        /// <summary>Whether <paramref name="candidate"/> shares the same heightmap grid resolution
        /// and size as <paramref name="self"/>, so raw grid-index traversal across the seam aligns.</summary>
        static bool IsCompatibleNormalNeighbor(TerrainData self, Terrain candidate, out TerrainData candidateData)
        {
            candidateData = candidate != null ? candidate.terrainData : null;
            return candidateData != null
                && candidateData.heightmapResolution == self.heightmapResolution
                && candidateData.size == self.size;
        }

        /// <summary>Height relative to <paramref name="selfOriginY"/> at grid coordinates, stepping
        /// across connected matching-grid neighbours when out of bounds and clamping otherwise.
        /// Own-tile samples stay in local height space so large world Y does not lose precision.</summary>
        static float RelativeHeightRespectingNeighbors(Terrain self, TerrainData data, float selfOriginY, int x, int z)
        {
            Terrain current = self;
            TerrainData currentData = data;
            if (x < 0 && current != null && IsCompatibleNormalNeighbor(currentData, current.leftNeighbor, out var leftData))
            {
                current = current.leftNeighbor;
                currentData = leftData;
                x += currentData.heightmapResolution - 1;
            }
            if (x >= currentData.heightmapResolution && current != null && IsCompatibleNormalNeighbor(currentData, current.rightNeighbor, out var rightData))
            {
                x -= currentData.heightmapResolution - 1;
                current = current.rightNeighbor;
                currentData = rightData;
            }
            if (z < 0 && current != null && IsCompatibleNormalNeighbor(currentData, current.bottomNeighbor, out var bottomData))
            {
                current = current.bottomNeighbor;
                currentData = bottomData;
                z += currentData.heightmapResolution - 1;
            }
            if (z >= currentData.heightmapResolution && current != null && IsCompatibleNormalNeighbor(currentData, current.topNeighbor, out var topData))
            {
                z -= currentData.heightmapResolution - 1;
                current = current.topNeighbor;
                currentData = topData;
            }
            float height = currentData.RawHeight(x, z) * (currentData.size.y / TerrainData.MaxHeight);
            if (!ReferenceEquals(current, self) && current != null)
                height += current.GetPosition().y - selfOriginY;
            return height;
        }

        /// <summary>Terrain patch vertex normal: 3x3 Sobel gradient over heights relative to this
        /// tile's origin, stepping across connected matching-grid neighbours and clamping at
        /// unconnected or mismatched borders (matches Unity 6000.0.71f1 Editor,
        /// tests/projects/grass, tests/projects/terrain, tests/projects/terrainlod,
        /// tests/projects/terrainpatchnormals).</summary>
        internal static Vector3 PatchVertexNormal(Terrain terrain, TerrainData data, int sx, int sz)
        {
            var scale = data.heightmapScale;
            float selfOriginY = terrain != null ? terrain.GetPosition().y : 0f;
            float h00 = RelativeHeightRespectingNeighbors(terrain, data, selfOriginY, sx - 1, sz - 1);
            float h01 = RelativeHeightRespectingNeighbors(terrain, data, selfOriginY, sx - 1, sz);
            float h02 = RelativeHeightRespectingNeighbors(terrain, data, selfOriginY, sx - 1, sz + 1);
            float h10 = RelativeHeightRespectingNeighbors(terrain, data, selfOriginY, sx, sz - 1);
            float h12 = RelativeHeightRespectingNeighbors(terrain, data, selfOriginY, sx, sz + 1);
            float h20 = RelativeHeightRespectingNeighbors(terrain, data, selfOriginY, sx + 1, sz - 1);
            float h21 = RelativeHeightRespectingNeighbors(terrain, data, selfOriginY, sx + 1, sz);
            float h22 = RelativeHeightRespectingNeighbors(terrain, data, selfOriginY, sx + 1, sz + 1);
            return TerrainData.SobelNormal(h00, h01, h02, h10, h12, h20, h21, h22, scale.x, scale.z);
        }

        /// <summary>A node's mesh for an edge mask: its 17 × 17 vertices (positions, the heightmap's
        /// normals, the heightmap's normalized coordinates in every uv channel) and the mask's
        /// indices; made once per node and mask, so cameras that see a node differently do not
        /// rebuild it.</summary>
        static Mesh PatchMesh(PatchTree tree, Terrain terrain, TerrainData data, int level, int x, int z, int mask)
        {
            long key = (((long)level << 40) | ((long)z << 20) | (uint)x) * 16 + mask;
            if (tree.Meshes.TryGetValue(key, out var mesh))
            {
                tree.MeshUseStamp[key] = tree.MeshUseClock;
                return mesh;
            }
            int step = 1 << level, span = PatchCells << level, resolution = data.heightmapResolution;
            var scale = data.heightmapScale;
            var vertices = new Vector3[PatchVertices * PatchVertices];
            var normals = new Vector3[vertices.Length];
            var uvs = new Vector2[vertices.Length];
            float inverse = 1f / (resolution - 1);
            for (int j = 0; j < PatchVertices; j++)
                for (int i = 0; i < PatchVertices; i++)
                {
                    int sx = x * span + i * step, sz = z * span + j * step, v = j * PatchVertices + i;
                    vertices[v] = new Vector3(sx * scale.x, data.Sample(sx, sz) * scale.y, sz * scale.z);
                    normals[v] = PatchVertexNormal(terrain, data, sx, sz);
                    uvs[v] = new Vector2(sx * inverse, sz * inverse);
                }
            mesh = new Mesh { name = "Terrain patch", hideFlags = HideFlags.HideAndDontSave };
            mesh.vertices = vertices;
            mesh.normals = normals;
            mesh.uv = uvs;
            // Native terrain supplies normalized XZ coordinates in all four UV channels,
            // including TEXCOORD1 used by the installed terrain lightmap shaders.
            mesh.uv2 = uvs;
            mesh.uv3 = uvs;
            mesh.uv4 = uvs;
            mesh.SetTriangles(PatchIndices(mask), 0, true);
            mesh.UpdateBounds();
            tree.Meshes[key] = mesh;
            tree.MeshUseStamp[key] = tree.MeshUseClock;
            return mesh;
        }

        /// <summary>Shared 17 × 17 grid mesh for instanced terrain patches (<c>positionOS.xy</c>
        /// holds the 0..16 cell vertex coordinates read by <c>TerrainInstancing</c>) with edge-fold
        /// mask <paramref name="mask"/>.</summary>
        static Mesh InstancedPatchMesh(int mask)
        {
            var mesh = s_InstancedPatchMeshes[mask];
            if (mesh != null) return mesh;
            var vertices = new Vector3[PatchVertices * PatchVertices];
            var normals = new Vector3[vertices.Length];
            var uvs = new Vector2[vertices.Length];
            float inv = 1f / PatchCells;
            for (int j = 0; j < PatchVertices; j++)
                for (int i = 0; i < PatchVertices; i++)
                {
                    int v = j * PatchVertices + i;
                    vertices[v] = new Vector3(i, j, 0f);
                    normals[v] = Vector3.up;
                    uvs[v] = new Vector2(i * inv, j * inv);
                }
            using (ObjectRegistry.AsAssets())
                mesh = new Mesh { name = "Terrain instanced patch", hideFlags = HideFlags.HideAndDontSave };
            mesh.vertices = vertices;
            mesh.normals = normals;
            mesh.uv = uvs;
            mesh.SetTriangles(PatchIndices(mask), 0, true);
            mesh.UpdateBounds();
            return s_InstancedPatchMeshes[mask] = mesh;
        }

        /// <summary>Cached per-patch <c>_TerrainPatchInstanceData</c> (<c>(xBase, yBase, skipScale, 0)</c>)
        /// for node (<paramref name="level"/>, <paramref name="x"/>, <paramref name="z"/>).</summary>
        static Dictionary<int, object> PatchInstanceProperties(PatchTree tree, int level, int x, int z)
        {
            long key = ((long)level << 40) | ((long)z << 20) | (uint)x;
            if (tree.InstanceProperties.TryGetValue(key, out var props)) return props;
            props = new Dictionary<int, object>(1)
            {
                [InstancedIds.PatchInstanceData] = new Vector4(x * PatchCells, z * PatchCells, 1 << level, 0f),
            };
            tree.InstanceProperties[key] = props;
            return props;
        }

        /// <summary>Two triangles a cell across its (x, z)-(x + 1, z + 1) diagonal, an edge next to
        /// a coarser node keeping only its even vertices (its odd ones folded onto the even vertex
        /// before them), dropping the triangles that fold flat.</summary>
        internal static int[] PatchIndices(int mask)
        {
            var cached = s_PatchIndices[mask];
            if (cached != null) return cached;
            var list = new List<int>(PatchCells * PatchCells * 6);
            int Fold(int i, int j)
            {
                if ((mask & 1) == 0 && i == 0 && (j & 1) != 0) j--;
                if ((mask & 2) == 0 && i == PatchCells && (j & 1) != 0) j--;
                if ((mask & 4) == 0 && j == PatchCells && (i & 1) != 0) i--;
                if ((mask & 8) == 0 && j == 0 && (i & 1) != 0) i--;
                return j * PatchVertices + i;
            }
            void Triangle(int a, int b, int c)
            {
                if (a == b || b == c || a == c) return;
                list.Add(a); list.Add(b); list.Add(c);
            }
            for (int j = 0; j < PatchCells; j++)
                for (int i = 0; i < PatchCells; i++)
                {
                    int v00 = Fold(i, j), v01 = Fold(i, j + 1), v11 = Fold(i + 1, j + 1), v10 = Fold(i + 1, j);
                    Triangle(v00, v01, v11);
                    Triangle(v00, v11, v10);
                }
            return s_PatchIndices[mask] = list.ToArray();
        }

        void DestroyPatches()
        {
            if (m_Patches != null)
                foreach (var mesh in m_Patches.Meshes.Values) DestroyImmediate(mesh);
            m_Patches = null;
            m_CachedPatches.Clear();
            m_CachedPatchesValid = false;
            m_CachedPatchesTree = null;
            m_CachedNeighbour0 = m_CachedNeighbour1 = m_CachedNeighbour2 = m_CachedNeighbour3 = null;
            m_LodCamera = null;
            m_LodFrame = -1;
            m_NeighborNormalStamp = default;
        }
    }
}
