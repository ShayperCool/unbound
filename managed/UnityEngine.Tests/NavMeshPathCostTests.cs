using System;
using System.Collections.Generic;
using DotRecast.Core.Numerics;
using DotRecast.Detour;
using Unbound.Runtime;
using UnityEngine.AI;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>The route the NavMesh path search picks.
    /// Documented (AI Navigation 2.0 manual, Areas and Costs,
    /// https://docs.unity3d.com/Packages/com.unity.ai.navigation@2.0/manual/AreasAndCosts.html): the
    /// cost of moving between nodes is distance times the cost of the area of the polygon, nodes are
    /// placed on the polygons, and the search does not always find the shortest path.
    /// Measured (tests/projects/navcost, Unity 6000.0.71f1): a polygon's node is placed once, at the
    /// point of the portal from the polygon it is first reached from nearest that polygon's node
    /// (kept 5% of the portal from its ends); a cheaper way found later changes its cost, not its
    /// place; a polygon's heuristic is the distance from the end to the polygon. The level is the
    /// probe's strip rig, its four polygons as Unity baked them: a 1 m Mud strip (area 4) across a
    /// 12 m ground from x -5.33 to 4, open at its +x end.</summary>
    public sealed class NavMeshPathCostTests
    {
        const int Mud = 4;
        const float CellSize = 1f / 6f, CellHeight = 1f / 12f;
        // Rig coordinates in cells (the polygons' vertices lie on the 1/6 m grid), shifted so that
        // every vertex has non-negative cells: x and z of the rig's centre are 6 m.
        const int Shift = 36;

        // The probe's strip rig polygons (x, z in metres from the rig's centre), in Unity's order.
        static readonly (int Area, (float X, float Z)[] Verts)[] s_Strip =
        {
            (0, new[] { (-16f / 3f, -16f / 3f), (-16f / 3f, -0.5f), (4f, -0.5f), (5.5f, -16f / 3f) }),
            (0, new[] { (4f, 0.5f), (-16f / 3f, 0.5f), (-16f / 3f, 5.5f), (5.5f, 5.5f) }),
            (0, new[] { (5.5f, -16f / 3f), (4f, -0.5f), (4f, 0.5f), (5.5f, 5.5f) }),
            (Mud, new[] { (-16f / 3f, 0.5f), (4f, 0.5f), (4f, -0.5f), (-16f / 3f, -0.5f) }),
        };


        /// <summary>A one-tile Detour NavMesh of the strip rig's polygons (neighbours by shared edges).</summary>
        static DtNavMeshQuery StripQuery()
        {
            var verts = new List<int>();
            var index = new Dictionary<(int, int), int>();
            int Vertex(float x, float z)
            {
                var key = ((int)MathF.Round(x / CellSize) + Shift, (int)MathF.Round(z / CellSize) + Shift);
                if (!index.TryGetValue(key, out int i))
                {
                    i = index[key] = verts.Count / 3;
                    verts.AddRange(new[] { key.Item1, 1, key.Item2 });
                }
                return i;
            }
            int nvp = DtDetour.DT_VERTS_PER_POLYGON;
            var polys = new int[s_Strip.Length * 2 * nvp];
            Array.Fill(polys, 0xffff);
            var areas = new int[s_Strip.Length];
            for (int p = 0; p < s_Strip.Length; p++)
            {
                areas[p] = s_Strip[p].Area;
                for (int j = 0; j < s_Strip[p].Verts.Length; j++) polys[p * 2 * nvp + j] = Vertex(s_Strip[p].Verts[j].X, s_Strip[p].Verts[j].Z);
            }
            // Edge j of a polygon (vertex j to j + 1) borders the polygon holding the same edge reversed.
            for (int p = 0; p < s_Strip.Length; p++)
            for (int j = 0, n = s_Strip[p].Verts.Length; j < n; j++)
            {
                int a = polys[p * 2 * nvp + j], b = polys[p * 2 * nvp + (j + 1) % n];
                for (int q = 0; q < s_Strip.Length; q++)
                for (int k = 0, m = s_Strip[q].Verts.Length; k < m; k++)
                    if (q != p && polys[q * 2 * nvp + k] == b && polys[q * 2 * nvp + (k + 1) % m] == a)
                        polys[p * 2 * nvp + nvp + j] = q;
            }
            var data = DtNavMeshBuilder.CreateNavMeshData(new DtNavMeshCreateParams
            {
                verts = verts.ToArray(),
                vertCount = verts.Count / 3,
                polys = polys,
                polyAreas = areas,
                polyFlags = new[] { 1, 1, 1, 1 },
                polyCount = s_Strip.Length,
                nvp = nvp,
                walkableHeight = 2f,
                walkableRadius = 0.5f,
                walkableClimb = 0.4f,
                bmin = RcVec3f.Zero,
                bmax = new RcVec3f(12f, 1f, 12f),
                cs = CellSize,
                ch = CellHeight,
                buildBvTree = true,
            });
            var mesh = new DtNavMesh();
            Assert.True(mesh.Init(data, nvp, 0).Succeeded());
            return new DtNavMeshQuery(mesh);
        }

        static RcVec3f At(float x, float z) => new RcVec3f(x + Shift * CellSize, CellHeight, z + Shift * CellSize);

        /// <summary>The interior corners of the path between two rig points at a Mud cost, as
        /// "x,z" pairs in the rig's coordinates ("direct" without any).</summary>
        static string Route(DtNavMeshQuery query, (float X, float Z) from, (float X, float Z) to, float mudCost)
        {
            var costs = new float[32];
            Array.Fill(costs, 1f);
            costs[Mud] = mudCost;
            var filter = AreaFilter.Of(NavMesh.AllAreas, costs);
            var extents = new RcVec3f(0.5f, 1f, 0.5f);
            Assert.True(query.FindNearestPoly(At(from.X, from.Z), extents, filter, out long start, out var a, out _).Succeeded());
            Assert.True(query.FindNearestPoly(At(to.X, to.Z), extents, filter, out long end, out var b, out _).Succeeded());
            var path = new long[16];
            Assert.True(query.FindPath(start, end, a, b, filter, path, out int count, path.Length).Succeeded());
            var corners = new DtStraightPath[16];
            Assert.True(query.FindStraightPath(a, b, path, count, corners, out int n, corners.Length, 0).Succeeded());
            var route = new List<string>();
            for (int i = 1; i + 1 < n; i++)
                route.Add($"{corners[i].pos.X - Shift * CellSize:0.###},{corners[i].pos.Z - Shift * CellSize:0.###}");
            return route.Count == 0 ? "direct" : string.Join(" ", route);
        }

        const string Around = "4,-0.5 4,0.5";

        /// <summary>Across the strip from x = 0: Unity crosses up to a Mud cost of 6.9154 and goes
        /// round from there (navcost strip.strip1 x0); nodes that moved to cheaper parents' portal
        /// points gave 6.299.</summary>
        [Fact]
        public void CrossingTheStripFlipsAtTheMeasuredCost()
        {
            var query = StripQuery();
            Assert.Equal("direct", Route(query, (0f, -4f), (0f, 4f), 6.88f));
            Assert.Equal(Around, Route(query, (0f, -4f), (0f, 4f), 6.95f));
            // The same crossing the other way (back0: 6.9171).
            Assert.Equal("direct", Route(query, (0f, 4f), (0f, -4f), 6.88f));
            Assert.Equal("4,0.5 4,-0.5", Route(query, (0f, 4f), (0f, -4f), 6.95f));
        }

        /// <summary>Near the strip's open end the polygon heuristic makes the route round the end
        /// cheap early: Unity goes round from a Mud cost of 1.401 for a crossing at x = 2 (strip1 x2;
        /// the node-distance heuristic gave 4.04).</summary>
        [Fact]
        public void NearTheOpenEndTheRouteRoundIsTakenEarly()
        {
            var query = StripQuery();
            Assert.Equal("direct", Route(query, (2f, -4f), (2f, 4f), 1.38f));
            Assert.Equal(Around, Route(query, (2f, -4f), (2f, 4f), 1.42f));
        }

        /// <summary>A diagonal from the same start shares the crossing's threshold (strip1 diag and
        /// x-4: 13.6871): the end polygon's node, placed when the polygon is first reached, is where
        /// both routes end, so the end's position does not weigh between them.</summary>
        [Fact]
        public void TheFirstPlacedNodeDecidesBetweenRoutesToTheSamePolygon()
        {
            var query = StripQuery();
            foreach (var to in new[] { (-4f, 4f), (2f, 4f) })
            {
                Assert.Equal("direct", Route(query, (-4f, -4f), to, 13.6f));
                Assert.NotEqual("direct", Route(query, (-4f, -4f), to, 13.75f));
            }
        }

        /// <summary>The funnel makes a corner only where the path must turn: a straight line through
        /// the strip's corner (4, -0.5) exactly has none there (tests/projects/navpath cost.*, hole.*:
        /// paths through a mesh vertex), one passing a little inside it turns there.</summary>
        [Fact]
        public void APathThroughAPortalEndExactlyHasNoCornerThere()
        {
            var query = StripQuery();
            Assert.Equal("direct", Route(query, (2f, -4.5f), (5f, 1.5f), 20f));
            Assert.Equal("4,-0.5", Route(query, (2f, -4.5f), (4.9f, 1.5f), 20f));
        }

        /// <summary>FindPath runs the same search as the sliced one (a start and end in one polygon
        /// is that polygon).</summary>
        [Fact]
        public void FindPathInOnePolygonIsThatPolygon()
        {
            var query = StripQuery();
            Assert.Equal("direct", Route(query, (-4f, -4f), (-2f, -2f), 3f));
        }

        [Fact]
        public void CarvingReconnectRequiresAReplacedGroundPrefixAndAnIntactTail()
        {
            var mesh = StripQuery().GetAttachedNavMesh();
            long current = mesh.GetPolyRefBase(mesh.GetTile(0));
            DtDetour.DecodePolyId(current, out int salt, out int tile, out _);
            long replaced = DtDetour.EncodePolyId(salt + 1, tile, 0);
            var removed = new Dictionary<long, int> { [replaced] = 2 };

            Assert.Equal(2, AgentSystem.CarvingRoutePrefixLength(mesh, new[] { replaced, replaced + 1, current }, removed));
            Assert.Equal(0, AgentSystem.CarvingRoutePrefixLength(mesh, new[] { current, replaced, current + 1 }, removed));
            Assert.Equal(0, AgentSystem.CarvingRoutePrefixLength(mesh, new[] { replaced + 2, current }, removed));
            Assert.Equal(0, AgentSystem.CarvingRoutePrefixLength(mesh, new[] { replaced, replaced + 1 }, removed));
        }

        sealed class PortalProbeQuery : DtNavMeshQuery
        {
            public PortalProbeQuery(DtNavMesh nav) : base(nav) { }
            public DtStatus Portal(long from, long to, out RcVec3f left, out RcVec3f right, out int fromType, out int toType)
                => GetPortalPoints(from, to, out left, out right, out fromType, out toType);
        }

        /// <summary>Reproduces Unity's funnel with a selectable reversed-portal policy so tests can
        /// verify that a real ground-to-ground corridor triggers FunnelCross(l, r) &lt; 0 and that
        /// swapping (l, r) without swapping (left, right) changes the emitted corners.</summary>
        static (int ReversedGroundPortals, List<RcVec3f> Corners) TraceGroundFunnel(
            DtNavMesh nav, RcVec3f startPos, RcVec3f endPos, long[] path, int count, int mode)
        {
            var query = new PortalProbeQuery(nav);
            // mode 0 = Unity (swap offsets l/r only), mode 1 = no swap, mode 2 = swap both offsets and points
            static float Cross(RcVec3f a, RcVec3f b) => a.Z * b.X - a.X * b.Z;
            static RcVec3f Offset(RcVec3f apex, RcVec3f p)
            {
                float x = p.X - apex.X, y = p.Y - apex.Y, z = p.Z - apex.Z;
                if (MathF.Abs(x) <= 1e-4f) x = 0f;
                if (MathF.Abs(y) <= 1e-4f) y = 0f;
                if (MathF.Abs(z) <= 1e-4f) z = 0f;
                return new RcVec3f(x, y, z);
            }
            var corners = new List<RcVec3f> { startPos };
            var apex = startPos;
            var portalLeft = startPos;
            var portalRight = startPos;
            RcVec3f leftSide = default, rightSide = default;
            int apexIndex = 0, leftIndex = 0, rightIndex = 0;
            int reversed = 0;
            for (int i = 0; i < count; i++)
            {
                RcVec3f left, right;
                bool ground = false;
                if (i + 1 < count)
                {
                    Assert.True(query.Portal(path[i], path[i + 1], out left, out right, out int ft, out int tt).Succeeded());
                    ground = ft == DtPolyTypes.DT_POLYTYPE_GROUND && tt == DtPolyTypes.DT_POLYTYPE_GROUND;
                    if (i == 0 && DtUtils.DistancePtSegSqr2D(apex, left, right, out _) < 0.002f * 0.002f) continue;
                }
                else
                {
                    left = right = endPos;
                }
                var l = Offset(apex, left);
                var r = Offset(apex, right);
                if (Cross(l, r) < 0f)
                {
                    if (ground)
                    {
                        reversed++;
                        if (mode == 0) (l, r) = (r, l);
                        else if (mode == 2) { (l, r) = (r, l); (left, right) = (right, left); }
                    }
                    else
                    {
                        (l, r) = (r, l);
                    }
                }
                bool beyondLeft = Cross(leftSide, r) < 0f;
                if (beyondLeft || Cross(rightSide, l) > 0f)
                {
                    var corner = beyondLeft ? portalLeft : portalRight;
                    int ci = beyondLeft ? leftIndex : rightIndex;
                    if (corners.Count == 0 || !corners[^1].Equals(corner)) corners.Add(corner);
                    apex = portalLeft = portalRight = corner;
                    leftSide = rightSide = default;
                    apexIndex = leftIndex = rightIndex = ci;
                    i = apexIndex;
                    continue;
                }
                if (Cross(leftSide, l) >= 0f) { leftSide = l; portalLeft = left; leftIndex = i; }
                if (Cross(rightSide, r) <= 0f) { rightSide = r; portalRight = right; rightIndex = i; }
            }
            if (corners.Count == 0 || !corners[^1].Equals(endPos)) corners.Add(endPos);
            return (reversed, corners);
        }

        static bool SameCorners(List<RcVec3f> a, List<RcVec3f> b)
        {
            if (a.Count != b.Count) return false;
            for (int i = 0; i < a.Count; i++)
                if (RcVec3f.Distance(a[i], b[i]) > 1e-4f) return false;
            return true;
        }

        [Fact]
        public void ReversedGroundPortalControlTriggersAndDiscriminatesFunnelRule()
        {
            // Two floors connected by a 4 m wide link: start A=(0,0,-2) on floor A crosses the wide
            // link onto floor B at z=4.0, then turns back (-Z) across a ground-to-ground portal on
            // floor B (e.g. a tile/cost boundary at z=3.5) heading to B=(+3,0,2) or (-3,0,2).
            // Because the wide link keeps the funnel open with apex at A, the ground-to-ground
            // portal on floor B is seen reversed (FunnelCross(l, r) < 0) strictly inside the funnel,
            // discriminating Unity's offset-only swap from both no-swap and full offset+point swap!
            var sourcesA = new List<NavMeshBuildSource>
            {
                new NavMeshBuildSource { shape = NavMeshBuildSourceShape.Box, size = new Vector3(12f, 0.1f, 6f), transform = Matrix4x4.TRS(new Vector3(0.037f, -0.05f, -3.047f), Quaternion.identity, Vector3.one), area = 0 },
            };
            var sourcesB = new List<NavMeshBuildSource>
            {
                new NavMeshBuildSource { shape = NavMeshBuildSourceShape.Box, size = new Vector3(12f, 0.1f, 8f), transform = Matrix4x4.TRS(new Vector3(0.037f, -0.05f, 4.953f), Quaternion.identity, Vector3.one), area = 0 },
                // Narrow Mud strip at z ≈ 3.2 forces a ground-to-ground portal strictly inside the
                // wide link's funnel cone when heading -Z into the open southern pocket (z ≈ 1.5).
                new NavMeshBuildSource { shape = NavMeshBuildSourceShape.Box, size = new Vector3(1.6f, 0.1f, 1.4f), transform = Matrix4x4.TRS(new Vector3(0.037f, -0.05f, 3.053f), Quaternion.identity, Vector3.one), area = 4 },
                // Block sides of z in [2.3, 4.1] so the path enters floor B at z=5.2 and must pass
                // southward through the narrow ground-to-ground portal before fanning out to z=1.5.
                new NavMeshBuildSource { shape = NavMeshBuildSourceShape.Box, size = new Vector3(4.5f, 1f, 1.8f), transform = Matrix4x4.TRS(new Vector3(-3.337f, 0.5f, 3.253f), Quaternion.identity, Vector3.one), area = 1 },
                new NavMeshBuildSource { shape = NavMeshBuildSourceShape.Box, size = new Vector3(4.5f, 1f, 1.8f), transform = Matrix4x4.TRS(new Vector3(3.337f, 0.5f, 3.253f), Quaternion.identity, Vector3.one), area = 1 },
            };
            var dataA = NavMeshBuilder.BuildNavMeshData(NavMesh.GetSettingsByID(0), sourcesA,
                new Bounds(new Vector3(0f, 0f, -3f), new Vector3(16f, 6f, 10f)), Vector3.zero, Quaternion.identity);
            var dataB = NavMeshBuilder.BuildNavMeshData(NavMesh.GetSettingsByID(0), sourcesB,
                new Bounds(new Vector3(0f, 0f, 5f), new Vector3(16f, 6f, 12f)), Vector3.zero, Quaternion.identity);
            var instA = NavMesh.AddNavMeshData(dataA);
            var instB = NavMesh.AddNavMeshData(dataB);
            var link = NavMesh.AddLink(new NavMeshLinkData
            {
                startPosition = new Vector3(0f, 0f, -0.8f),
                endPosition = new Vector3(0f, 0f, 5.2f),
                width = 4f,
                costModifier = -1f,
                bidirectional = true,
                area = 0,
                agentTypeID = 0,
            });
            try
            {
                var surface = System.Linq.Enumerable.First(NavWorld.Surfaces);
                var costs = new float[32];
                Array.Fill(costs, 1f);
                var filter = AreaFilter.Of(NavMesh.AllAreas, costs);
                var discriminating = new[]
                {
                    ("south_right", new Vector3(0f, 0f, -2.5f), new Vector3(2.5f, 0f, 1.5f)),
                    ("south_left", new Vector3(0f, 0f, -2.5f), new Vector3(-2.5f, 0f, 1.5f)),
                    ("mid_right", new Vector3(0f, 0f, -2.5f), new Vector3(0.5f, 0f, 1.5f)),
                    ("mid_left", new Vector3(0f, 0f, -2.5f), new Vector3(-0.5f, 0f, 1.5f)),
                };
                foreach (var (_, a, b) in discriminating)
                {
                    Assert.True(surface.Query.FindNearestPoly(NavMesh.V(a), new RcVec3f(1f, 1f, 1f), filter, out long sr, out var sp, out _).Succeeded());
                    Assert.True(surface.Query.FindNearestPoly(NavMesh.V(b), new RcVec3f(1f, 1f, 1f), filter, out long er, out var ep, out _).Succeeded());
                    var polyPath = new long[128];
                    Assert.True(surface.Query.FindPath(sr, er, sp, ep, filter, polyPath, out int pc, polyPath.Length).Succeeded());
                    var m0 = TraceGroundFunnel(surface.Mesh, sp, ep, polyPath, pc, 0);
                    var m1 = TraceGroundFunnel(surface.Mesh, sp, ep, polyPath, pc, 1);
                    var m2 = TraceGroundFunnel(surface.Mesh, sp, ep, polyPath, pc, 2);
                    Assert.True(m0.ReversedGroundPortals >= 1);
                    Assert.False(SameCorners(m0.Corners, m1.Corners));
                    Assert.False(SameCorners(m0.Corners, m2.Corners));
                    Assert.False(SameCorners(m1.Corners, m2.Corners));

                    // Verify live CalculatePath emits the offset-only-swap ground corner (at x ≈ 0, z ≈ 3.83)
                    // rather than the unswapped link-end detour or the full-swap (±0.5, z ≈ 3.83) corner.
                    var path = new NavMeshPath();
                    Assert.True(NavMesh.CalculatePath(a, b, NavMesh.AllAreas, path));
                    Assert.Equal(NavMeshPathStatus.PathComplete, path.status);
                    Assert.Contains(path.corners, c => MathF.Abs(c.z - 3.833f) < 0.05f && MathF.Abs(c.x) < 0.05f);
                }

                // Unreversed straight control: never reverses a ground portal and all three policies agree.
                {
                    var a = new Vector3(0f, 0f, -2.5f);
                    var b = new Vector3(0.5f, 0f, 7.5f);
                    Assert.True(surface.Query.FindNearestPoly(NavMesh.V(a), new RcVec3f(1f, 1f, 1f), filter, out long sr, out var sp, out _).Succeeded());
                    Assert.True(surface.Query.FindNearestPoly(NavMesh.V(b), new RcVec3f(1f, 1f, 1f), filter, out long er, out var ep, out _).Succeeded());
                    var polyPath = new long[128];
                    Assert.True(surface.Query.FindPath(sr, er, sp, ep, filter, polyPath, out int pc, polyPath.Length).Succeeded());
                    var m0 = TraceGroundFunnel(surface.Mesh, sp, ep, polyPath, pc, 0);
                    var m1 = TraceGroundFunnel(surface.Mesh, sp, ep, polyPath, pc, 1);
                    var m2 = TraceGroundFunnel(surface.Mesh, sp, ep, polyPath, pc, 2);
                    Assert.Equal(0, m0.ReversedGroundPortals);
                    Assert.True(SameCorners(m0.Corners, m1.Corners));
                    Assert.True(SameCorners(m0.Corners, m2.Corners));
                }
            }
            finally
            {
                NavMesh.RemoveLink(link);
                NavMesh.RemoveNavMeshData(instB);
                NavMesh.RemoveNavMeshData(instA);
            }
        }
    }
}
