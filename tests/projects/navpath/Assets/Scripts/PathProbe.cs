using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using UnityEngine;
using UnityEngine.AI;

/// <summary>
/// NavMesh path-cost, query and agent-placement scenarios on runtime-built levels, run identically
/// in the Unity Editor (the reference) and in Unbound when <c>NAVPATH_PROBE_OUT</c> names the JSON
/// file to write. <c>NAVPATH_PROBE_ONLY</c> limits the run to scenarios whose name starts with it.
///
/// Every level is a floor of box sources with area boxes cut into it (area 1 = a hole, other
/// areas = costs), so the route a query picks only depends on the NavMesh and on the path search.
/// </summary>
public class PathProbe : MonoBehaviour
{
    const int Water = 3;
    const int Mud = 4;
    const int Blocked = 1;
    static readonly float[] DefaultCosts = { 1f, 1f, 2f, 3f, 2f };

    static string Only => Environment.GetEnvironmentVariable("NAVPATH_PROBE_ONLY") ?? "";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Create()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("NAVPATH_PROBE_OUT")) ||
            Environment.GetEnvironmentVariable("NAVPATH_PROBE_PROFILE") == "layers") return;
        new GameObject("PathProbe").AddComponent<PathProbe>();
    }

    // ------------------------------------------------------------------ helpers

    struct Part
    {
        public Vector3 Center, Size;
        public int Area;
        public float Yaw;

        public Part(float x, float z, float w, float d, int area, float yaw = 0f)
        {
            Center = new Vector3(x, 0f, z);
            Size = new Vector3(w, 0f, d);
            Area = area;
            Yaw = yaw;
        }
    }

    // Parts sit off the voxel grid (cells of 1/6 m): a box edge exactly on a cell boundary is
    // rasterized differently by the builders and would hide the routes.
    static readonly Vector2 Off = new Vector2(0.037f, 0.053f);

    /// <summary>A flat floor (top at y = 0) of the given half extent, with parts whose top is
    /// level with it (a cost area) or sticks out of it (a hole, area 1).</summary>
    static NavMeshDataInstance Level(float half, params Part[] parts)
    {
        var sources = new List<NavMeshBuildSource>
        {
            Source(new Vector3(0f, -0.05f, 0f), new Vector3(half * 2f, 0.1f, half * 2f), 0, 0f),
        };
        foreach (var p in parts)
        {
            bool hole = p.Area == Blocked;
            float height = hole ? 1f : 0.1f;
            sources.Add(Source(new Vector3(p.Center.x + Off.x, hole ? 0.5f : -0.05f, p.Center.z + Off.y), new Vector3(p.Size.x, height, p.Size.z), p.Area, p.Yaw));
        }
        var bounds = new Bounds(Vector3.zero, new Vector3(half * 2f + 4f, 10f, half * 2f + 4f));
        var data = NavMeshBuilder.BuildNavMeshData(NavMesh.GetSettingsByID(0), sources, bounds, Vector3.zero, Quaternion.identity);
        var instance = NavMesh.AddNavMeshData(data);
        LogMesh();
        return instance;
    }

    static int s_Levels;

    /// <summary>The NavMesh's polygons (a fan of triangles from CalculateTriangulation is one
    /// polygon), each as its vertices in order, sorted: how a carved hole splits and merges them.</summary>
    static void LogPolygons(string key)
    {
        var t = NavMesh.CalculateTriangulation();
        var polygons = new List<string>();
        var current = new List<int>();
        for (int i = 0; i + 2 < t.indices.Length; i += 3)
        {
            int a = t.indices[i], b = t.indices[i + 1], c = t.indices[i + 2];
            if (current.Count > 0 && current[0] == a && current[current.Count - 1] == b)
            {
                current.Add(c);
                continue;
            }
            if (current.Count > 0) polygons.Add(Poly(t.vertices, current));
            current.Clear();
            current.Add(a);
            current.Add(b);
            current.Add(c);
        }
        if (current.Count > 0) polygons.Add(Poly(t.vertices, current));
        polygons.Sort(string.CompareOrdinal);
        ProbeLog.Value(key + ".count", polygons.Count);
        for (int i = 0; i < polygons.Count; i++) ProbeLog.Value(key + ".p" + i, polygons[i]);
    }

    static string Poly(Vector3[] vertices, List<int> indices)
    {
        var list = new List<string>();
        foreach (int i in indices) list.Add(Name(vertices[i].x) + "," + Name(vertices[i].z));
        // Start at the smallest vertex so the same polygon reads the same.
        int first = 0;
        for (int i = 1; i < list.Count; i++) if (string.CompareOrdinal(list[i], list[first]) < 0) first = i;
        var rotated = new List<string>();
        for (int i = 0; i < list.Count; i++) rotated.Add(list[(first + i) % list.Count]);
        return string.Join(" ", rotated);
    }

    /// <summary>The NavMesh just built: its triangle count, and its vertices (sorted), so a route
    /// that differs can be told from a mesh that differs.</summary>
    static void LogMesh()
    {
        var t = NavMesh.CalculateTriangulation();
        var vertices = new SortedSet<string>(StringComparer.Ordinal);
        foreach (var v in t.vertices)
            vertices.Add(Name(v.x) + "," + Name(v.y) + "," + Name(v.z));
        string key = "mesh" + s_Levels++;
        ProbeLog.Value(key + ".triangles", t.indices.Length / 3);
        ProbeLog.Value(key + ".vertices", string.Join(" ", vertices));
    }

    static NavMeshBuildSource Source(Vector3 center, Vector3 size, int area, float yaw) => new NavMeshBuildSource
    {
        shape = NavMeshBuildSourceShape.Box,
        size = size,
        transform = Matrix4x4.TRS(center, Quaternion.Euler(0f, yaw, 0f), Vector3.one),
        area = area,
    };

    static void ResetCosts()
    {
        for (int i = 0; i < DefaultCosts.Length; i++) NavMesh.SetAreaCost(i, DefaultCosts[i]);
    }

    static string Name(float v) => v.ToString("0.###", System.Globalization.CultureInfo.InvariantCulture);

    static void Path(string key, Vector3 a, Vector3 b, int mask = NavMesh.AllAreas)
    {
        var path = new NavMeshPath();
        bool ok = NavMesh.CalculatePath(a, b, mask, path);
        ProbeLog.Value(key + ".ok", ok);
        ProbeLog.Value(key + ".status", path.status.ToString());
        var corners = path.corners;
        ProbeLog.Value(key + ".n", corners.Length);
        for (int i = 0; i < corners.Length; i++) ProbeLog.Value(key + ".c" + i, corners[i]);
    }

    IEnumerator Frames(int n)
    {
        for (int i = 0; i < n; i++) yield return null;
    }

    // Agents sampled again in LateUpdate (after the frame's NavMesh update), keyed by prefix.
    readonly List<(string, NavMeshAgent)> m_Late = new List<(string, NavMeshAgent)>();
    int m_LateFrame;

    // Run once at the next LateUpdate, before the agents are sampled there.
    readonly List<Action> m_LateActions = new List<Action>();

    void LateUpdate()
    {
        if (m_LateActions.Count > 0)
        {
            var actions = m_LateActions.ToArray();
            m_LateActions.Clear();
            foreach (var action in actions) action();
        }
        if (m_Late.Count == 0) return;
        m_LateFrame++;
        foreach (var (k, agent) in m_Late) Log(k + ".late" + m_LateFrame, agent);
        if (m_LateFrame >= 3) m_Late.Clear();
    }

    void Watch(IEnumerable<(string, NavMeshAgent)> agents)
    {
        m_Late.Clear();
        m_LateFrame = 0;
        m_Late.AddRange(agents);
    }

    // ------------------------------------------------------------------ run

    IEnumerator Start()
    {
        Time.captureDeltaTime = 0.02f;
        yield return null;
        string profile = Environment.GetEnvironmentVariable("NAVPATH_PROBE_PROFILE");
        // A dedicated profile runs its own scenario; the main profile runs no steer.* or funnel.* one.
        string dedicated = profile == "obstacle-separation" ? "steer.separation"
            : profile == "obstacle-shapes" ? "steer.shapes"
            : profile == "reversed-portal" ? "funnel.reversed" : null;
        foreach (var (name, body) in new (string, Func<IEnumerator>)[]
        {
            ("cost.pool", CostPool),
            ("cost.offset", CostOffset),
            ("cost.strips", CostStrips),
            ("cost.mixed", CostMixed),
            ("hole.symmetric", HoleSymmetric),
            ("hole.shapes", HoleShapes),
            ("carve.sides", CarveSides),
            ("carve.mud", CarveMud),
            ("ray.area", RayArea),
            ("snap.enable", SnapEnable),
            ("snap.reach", SnapReach),
            ("snap.reachtype", SnapReachType),
            ("snap.warp", SnapWarp),
            ("snap.destination", SnapDestination),
            ("sync.updatePosition", SyncUpdatePosition),
            ("link.snap", LinkSnap),
            ("link.wide", LinkWide),
            ("link.wideoff", LinkWideOff),
            ("link.repath", LinkRepath),
            ("link.widetile", LinkWideTile),
            ("link.slope", LinkSlope),
            ("carve.shortcut", CarveShortcut),
            ("carve.rules", CarveRules),
            ("nearest.sides", NearestSides),
            ("place.moved", PlaceMoved),
            ("place.adjacent", PlaceAdjacent),
            ("place.links", PlaceLinks),
            ("replan.vis", ReplanVisibility),
            ("replan.topo", () => ReplanTopology(false)),
            ("replan.topofar", () => ReplanTopology(true)),
            ("replan.budget", () => ReplanTopology(false, 1)),
            ("replan.none", ReplanNone),
            ("steer.separation", ObstacleSeparation),
            ("steer.shapes", ObstacleShapes),
            ("funnel.reversed", FunnelReversed),
        })
        {
            if ((dedicated == null ? (name.StartsWith("steer.") || name.StartsWith("funnel.")) : name != dedicated) || !name.StartsWith(Only)) continue;
            ProbeLog.Begin(name);
            var steps = body();
            while (true)
            {
                bool more;
                try { more = steps.MoveNext(); }
                catch (Exception e)
                {
                    ProbeLog.Error(e);
                    Debug.LogException(e);
                    break;
                }
                if (!more) break;
                yield return steps.Current;
            }
            ResetCosts();
            NavMesh.RemoveAllNavMeshData();
        }
        File.WriteAllText(Environment.GetEnvironmentVariable("NAVPATH_PROBE_OUT"), ProbeLog.Json());
        Debug.Log("NavPath probe written");
        enabled = false;
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    // ------------------------------------------------------------------ path costs

    /// <summary>A water pool in the middle of a wide floor: through it or around it, as its cost
    /// grows (the sides tie at about 1.47).</summary>
    IEnumerator CostPool()
    {
        Level(14f, new Part(0f, 0f, 6f, 8f, Water));
        foreach (float cost in new[] { 1.2f, 1.4f, 1.45f, 1.5f, 1.6f, 2f, 3f, 5f, 20f })
        {
            NavMesh.SetAreaCost(Water, cost);
            string c = "c" + Name(cost);
            Path(c + ".across", new Vector3(-8f, 0f, 0f), new Vector3(8f, 0f, 0f));
            Path(c + ".high", new Vector3(-8f, 0f, 1.5f), new Vector3(8f, 0f, 1.5f));
            Path(c + ".low", new Vector3(-8f, 0f, -3f), new Vector3(8f, 0f, 2f));
            Path(c + ".short", new Vector3(-5f, 0f, 0f), new Vector3(5f, 0f, 0.5f));
            Path(c + ".from", new Vector3(0f, 0f, -2f), new Vector3(9f, 0f, 6f));
        }
        yield break;
    }

    /// <summary>Pools of other sizes and places, and a start inside the pool.</summary>
    IEnumerator CostOffset()
    {
        Level(14f, new Part(3f, 2f, 10f, 3f, Water), new Part(-5f, -4f, 2f, 7f, Water));
        foreach (float cost in new[] { 1.5f, 2f, 4f, 10f })
        {
            NavMesh.SetAreaCost(Water, cost);
            string c = "c" + Name(cost);
            Path(c + ".a", new Vector3(-9f, 0f, 2f), new Vector3(10f, 0f, 2f));
            Path(c + ".b", new Vector3(-9f, 0f, -4f), new Vector3(3f, 0f, 6f));
            Path(c + ".c", new Vector3(3f, 0f, 2f), new Vector3(-9f, 0f, 2f));
            Path(c + ".d", new Vector3(-5f, 0f, -4f), new Vector3(8f, 0f, -4f));
            Path(c + ".e", new Vector3(-12f, 0f, -8f), new Vector3(12f, 0f, 6f));
        }
        yield break;
    }

    /// <summary>Full-width strips of two cost areas that cannot be avoided: only where the path
    /// crosses them can change.</summary>
    IEnumerator CostStrips()
    {
        Level(12f, new Part(-4f, 0f, 3f, 24f, Water), new Part(4f, 0f, 2f, 24f, Mud));
        foreach (float cost in new[] { 1.5f, 5f })
        {
            NavMesh.SetAreaCost(Water, cost);
            NavMesh.SetAreaCost(Mud, 7f - cost);
            string c = "c" + Name(cost);
            Path(c + ".a", new Vector3(-9f, 0f, -6f), new Vector3(9f, 0f, 6f));
            Path(c + ".b", new Vector3(-9f, 0f, 6f), new Vector3(9f, 0f, -6f));
            Path(c + ".c", new Vector3(-2f, 0f, 9f), new Vector3(8f, 0f, -9f));
        }
        yield break;
    }

    /// <summary>A pool with a hole in it and a mud strip: costs and a wall together.</summary>
    IEnumerator CostMixed()
    {
        Level(14f, new Part(0f, 0f, 8f, 10f, Water), new Part(0f, 0f, 2f, 3f, Blocked), new Part(-9f, 4f, 2f, 12f, Mud));
        foreach (float cost in new[] { 1.5f, 2.5f, 8f })
        {
            NavMesh.SetAreaCost(Water, cost);
            string c = "c" + Name(cost);
            Path(c + ".a", new Vector3(-12f, 0f, 0f), new Vector3(12f, 0f, 0f));
            Path(c + ".b", new Vector3(-12f, 0f, 9f), new Vector3(12f, 0f, -9f));
            Path(c + ".c", new Vector3(-6f, 0f, -3f), new Vector3(6f, 0f, 3f));
            Path(c + ".d", new Vector3(0f, 0f, -4f), new Vector3(0f, 0f, 4f));
        }
        yield break;
    }

    // ------------------------------------------------------------------ holes

    static readonly (Vector3, Vector3)[] CrossPairs =
    {
        (new Vector3(-10f, 0f, 0f), new Vector3(10f, 0f, 0f)),
        (new Vector3(-10f, 0f, -3f), new Vector3(10f, 0f, 3f)),
        (new Vector3(-10f, 0f, 2f), new Vector3(10f, 0f, 2f)),
        (new Vector3(-7f, 0f, 5f), new Vector3(8f, 0f, -6f)),
        (new Vector3(0f, 0f, -9f), new Vector3(0f, 0f, 9f)),
    };

    /// <summary>One box hole moved a little off the line between the two ends: the shorter side
    /// wins, an exact tie keeps one fixed side.</summary>
    IEnumerator HoleSymmetric()
    {
        foreach (float z in new[] { 0f, 0.1f, 0.5f, -0.5f, 2f })
        {
            Level(14f, new Part(0f, z, 2f, 2f, Blocked));
            string k = "z" + Name(z);
            Path(k + ".a", CrossPairs[0].Item1, CrossPairs[0].Item2);
            Path(k + ".b", CrossPairs[1].Item1, CrossPairs[1].Item2);
            NavMesh.RemoveAllNavMeshData();
        }
        foreach (float w in new[] { 1f, 4f, 9f })
        {
            Level(14f, new Part(0f, 0.3f, 2f, w, Blocked));
            string k = "w" + Name(w);
            Path(k + ".a", CrossPairs[0].Item1, CrossPairs[0].Item2);
            Path(k + ".b", CrossPairs[2].Item1, CrossPairs[2].Item2);
            NavMesh.RemoveAllNavMeshData();
        }
        yield break;
    }

    /// <summary>Several holes: a wall with a gap, two boxes, a turned box, an L.</summary>
    IEnumerator HoleShapes()
    {
        var variants = new (string, Part[])[]
        {
            ("wallgap", new[] { new Part(0f, -6f, 2f, 10f, Blocked), new Part(0f, 7f, 2f, 8f, Blocked) }),
            ("two", new[] { new Part(-3f, 1f, 2f, 2f, Blocked), new Part(3f, -1.5f, 3f, 2f, Blocked) }),
            ("turned", new[] { new Part(0f, 0.4f, 5f, 2f, Blocked, 30f) }),
            ("ell", new[] { new Part(0f, 0f, 2f, 8f, Blocked), new Part(2.5f, 3f, 5f, 2f, Blocked) }),
            ("pocket", new[] { new Part(2f, 0f, 6f, 6f, Blocked), new Part(2f, 0f, 2f, 2f, Water) }),
        };
        foreach (var (name, parts) in variants)
        {
            Level(14f, parts);
            for (int i = 0; i < CrossPairs.Length; i++)
                Path(name + ".p" + i, CrossPairs[i].Item1, CrossPairs[i].Item2);
            NavMesh.RemoveAllNavMeshData();
        }
        yield break;
    }

    // ------------------------------------------------------------------ carving

    static NavMeshObstacle Carver(float x, float z, Vector3 size)
    {
        var go = new GameObject("Carver");
        go.transform.position = new Vector3(x, 0.5f, z);
        var obstacle = go.AddComponent<NavMeshObstacle>();
        obstacle.shape = NavMeshObstacleShape.Box;
        obstacle.size = size;
        obstacle.carving = true;
        obstacle.carveOnlyStationary = false;
        return obstacle;
    }

    /// <summary>A carved box on the line between two ends, moved a little: the side the path
    /// takes round the hole.</summary>
    IEnumerator CarveSides()
    {
        Level(14f);
        yield return Frames(2);
        foreach (var (name, x, z, size) in new[]
        {
            ("a", 2f, 0f, new Vector3(1f, 1f, 3f)),
            ("b", 2f, 0.25f, new Vector3(1f, 1f, 3f)),
            ("c", 2f, 1f, new Vector3(1f, 1f, 3f)),
            ("d", -3f, -0.5f, new Vector3(3f, 1f, 1f)),
            ("e", 0f, 0f, new Vector3(4f, 1f, 4f)),
        })
        {
            var carver = Carver(x, z, size);
            yield return Frames(4);
            LogPolygons("poly" + name);
            Path(name + ".a", new Vector3(-8f, 0f, 0f), new Vector3(8f, 0f, 0f));
            Path(name + ".b", new Vector3(-8f, 0f, -2f), new Vector3(8f, 0f, 2.5f));
            Path(name + ".c", new Vector3(8f, 0f, 0.5f), new Vector3(-8f, 0f, 0.5f));
            Path(name + ".d", new Vector3(0f, 0f, -8f), new Vector3(0f, 0f, 8f));
            Destroy(carver.gameObject);
            yield return Frames(4);
        }
    }

    /// <summary>The original blocked-lane setting: a carved box beside a mud strip.</summary>
    IEnumerator CarveMud()
    {
        Level(14f, new Part(3f, 4f, 4f, 3f, Mud));
        yield return Frames(2);
        foreach (float cost in new[] { 1.5f, 3f })
        {
            NavMesh.SetAreaCost(Mud, cost);
            foreach (var (name, z) in new[] { ("a", 7.5f), ("b", 6.5f), ("c", 5.5f), ("d", 4f) })
            {
                var carver = Carver(2f, z, new Vector3(1f, 1f, 3f));
                yield return Frames(4);
                if (cost == 1.5f) LogPolygons("poly" + name);
                string k = "c" + Name(cost) + name;
                Path(k + ".a", new Vector3(-8f, 0f, z), new Vector3(8f, 0f, z));
                Path(k + ".b", new Vector3(-8f, 0f, 9f), new Vector3(8f, 0f, 2f));
                Destroy(carver.gameObject);
                yield return Frames(4);
            }
        }
    }

    // ------------------------------------------------------------------ raycast area masks

    static void Ray(string key, Vector3 a, Vector3 b, int mask)
    {
        bool blocked = NavMesh.Raycast(a, b, out var hit, mask);
        ProbeLog.Value(key + ".blocked", blocked);
        ProbeLog.Value(key + ".position", hit.position);
        ProbeLog.Value(key + ".normal", hit.normal);
        ProbeLog.Value(key + ".distance", hit.distance);
        ProbeLog.Value(key + ".mask", hit.mask);
        ProbeLog.Value(key + ".hit", hit.hit);
    }

    /// <summary>Rays that cross a water strip and a mud strip, with the area masks excluding them,
    /// with a wall and with the mask excluding the start's own area.</summary>
    IEnumerator RayArea()
    {
        Level(12f, new Part(0f, 0f, 3f, 24f, Water), new Part(6f, 0f, 2f, 10f, Mud), new Part(-7f, 2f, 1f, 6f, Blocked));
        int all = NavMesh.AllAreas;
        int noWater = ~(1 << Water);
        int noMud = ~(1 << Mud);
        int onlyWater = 1 << Water;
        int onlyWalkable = 1;
        int walkMud = 1 | (1 << Mud);
        foreach (var (name, mask) in new[] { ("all", all), ("noWater", noWater), ("noMud", noMud), ("onlyWalk", onlyWalkable), ("walkMud", walkMud), ("onlyWater", onlyWater) })
        {
            Ray(name + ".across", new Vector3(-6f, 0f, -3f), new Vector3(10f, 0f, -3f), mask);
            Ray(name + ".mud", new Vector3(2.5f, 0f, 0f), new Vector3(9f, 0f, 1f), mask);
            Ray(name + ".diag", new Vector3(-5f, 0f, -8f), new Vector3(4f, 0f, 5f), mask);
            Ray(name + ".wall", new Vector3(-10f, 0f, 2f), new Vector3(-4f, 0f, 2f), mask);
            Ray(name + ".inside", new Vector3(0f, 0f, 3f), new Vector3(-6f, 0f, 3f), mask);
            Ray(name + ".end", new Vector3(-9f, 0f, -6f), new Vector3(0.5f, 0f, -6f), mask);
            Ray(name + ".short", new Vector3(-1.2f, 0f, 6f), new Vector3(-0.2f, 0f, 6f), mask);
        }
        // A start far from the NavMesh, and one just above an excluded polygon.
        Ray("far", new Vector3(30f, 0f, 0f), new Vector3(0f, 0f, 0f), all);
        Ray("farMasked", new Vector3(-6f, 0f, 20f), new Vector3(-6f, 0f, 0f), noWater);
        // The filter variants take the same masks.
        var filter = new NavMeshQueryFilter { agentTypeID = 0, areaMask = noWater };
        bool b = NavMesh.Raycast(new Vector3(-6f, 0f, 6f), new Vector3(10f, 0f, 6f), out var h, filter);
        ProbeLog.Value("filter.blocked", b);
        ProbeLog.Value("filter.position", h.position);
        ProbeLog.Value("filter.mask", h.mask);
        yield break;
    }

    // ------------------------------------------------------------------ agent placement

    static void Log(string key, NavMeshAgent agent)
    {
        ProbeLog.Value(key + ".position", agent.transform.position);
        ProbeLog.Value(key + ".next", agent.nextPosition);
        ProbeLog.Value(key + ".onMesh", agent.isOnNavMesh);
    }

    static readonly float[] Heights = { 0f, 0.4f, 1.2f, 1.9f, -0.3f };

    /// <summary>Agents enabled at heights above and below the floor and beside its edge: where the
    /// transform is right after enabling, then in the next updates.</summary>
    IEnumerator SnapEnable()
    {
        Level(10f, new Part(0f, 0f, 2f, 2f, Water));
        yield return Frames(1);
        var made = new List<(string, NavMeshAgent)>();
        for (int i = 0; i < Heights.Length; i++)
        {
            string k = "h" + Name(Heights[i]);
            var go = new GameObject(k);
            go.transform.position = new Vector3(-6f + i * 2f, Heights[i], -4f);
            var agent = go.AddComponent<NavMeshAgent>();
            Log(k + ".added", agent);
            made.Add((k, agent));
        }
        // Outside the NavMesh's edge, within and beyond the agent radius.
        foreach (float dx in new[] { 0.2f, 0.6f })
        {
            string k = "edge" + Name(dx);
            var go = new GameObject(k);
            go.transform.position = new Vector3(10f + dx, 0.3f, 5f);
            var agent = go.AddComponent<NavMeshAgent>();
            Log(k + ".added", agent);
            made.Add((k, agent));
        }
        // Disabled game objects activated later, and agents toggled.
        {
            var go = new GameObject("inactive");
            go.SetActive(false);
            go.transform.position = new Vector3(4f, 1.2f, -4f);
            var agent = go.AddComponent<NavMeshAgent>();
            go.SetActive(true);
            Log("inactive.activated", agent);
            made.Add(("inactive", agent));
        }
        {
            var go = new GameObject("toggled");
            go.transform.position = new Vector3(6f, 1.2f, -4f);
            var agent = go.AddComponent<NavMeshAgent>();
            agent.enabled = false;
            go.transform.position = new Vector3(6f, 0.9f, -4f);
            agent.enabled = true;
            Log("toggled.enabled", agent);
            made.Add(("toggled", agent));
        }
        {
            var go = new GameObject("offset");
            go.transform.position = new Vector3(8f, 0.8f, -4f);
            var agent = go.AddComponent<NavMeshAgent>();
            agent.baseOffset = 0.5f;
            Log("offset.set", agent);
            made.Add(("offset", agent));
        }
        // Copies of an active and of a disabled template.
        {
            var template = new GameObject("template");
            template.transform.position = new Vector3(-8f, 0.9f, 4f);
            var tAgent = template.AddComponent<NavMeshAgent>();
            var copy = Instantiate(template);
            copy.transform.position = new Vector3(-8f, 0.9f, 6f);
            var cAgent = copy.GetComponent<NavMeshAgent>();
            Log("copy.instantiated", cAgent);
            made.Add(("copy", cAgent));
            var off = new GameObject("offTemplate");
            off.SetActive(false);
            off.AddComponent<NavMeshAgent>();
            off.transform.position = new Vector3(-6f, 0.9f, 6f);
            var copy2 = Instantiate(off);
            Log("copyOff.instantiated", copy2.GetComponent<NavMeshAgent>());
            copy2.SetActive(true);
            Log("copyOff.activated", copy2.GetComponent<NavMeshAgent>());
            made.Add(("copyOff", copy2.GetComponent<NavMeshAgent>()));
            made.Add(("template", tAgent));
        }
        Watch(made);
        for (int f = 1; f <= 3; f++)
        {
            yield return null;
            foreach (var (k, agent) in made) Log(k + ".f" + f, agent);
        }
    }

    /// <summary>How far from the NavMesh an agent can still be placed on it, sideways and in height.</summary>
    IEnumerator SnapReach()
    {
        Level(10f);
        yield return Frames(1);
        int n = 0;
        foreach (float dx in new[] { 0.5f, 1f, 1.5f, 2f, 2.5f, 3f, 4f, 6f, 8f, 9f, 10f, 11f, 12f, 13f, 14f, 15f, 16f, 18f, 20f, 50f })
        {
            var go = new GameObject("side" + n);
            go.transform.position = new Vector3(9.5f + dx, 0f, -4f + (n % 3) * 3f + (n / 3) * 0.1f);
            var agent = go.AddComponent<NavMeshAgent>();
            string k = "side" + Name(dx);
            ProbeLog.Value(k + ".onMesh", agent.isOnNavMesh);
            ProbeLog.Value(k + ".x", agent.nextPosition.x);
            n++;
            Destroy(go);
        }
        n = 0;
        foreach (float dy in new[] { 1f, 2f, 2.5f, 3f, 4f, 5f, 6f, 7f, 8f, 9f, 10f, 30f, -1f, -2f, -3f, -4f, -5f, -6f, -7f, -8f, -9f, -10f, -30f })
        {
            var go = new GameObject("up" + n);
            go.transform.position = new Vector3(-4f + (n % 4) * 2f, dy, 2f + (n / 4) * 2f);
            var agent = go.AddComponent<NavMeshAgent>();
            string k = "up" + Name(dy);
            ProbeLog.Value(k + ".onMesh", agent.isOnNavMesh);
            ProbeLog.Value(k + ".y", agent.nextPosition.y);
            n++;
            Destroy(go);
        }
        // Warp reaches as far (the same placement).
        var w = new GameObject("w").AddComponent<NavMeshAgent>();
        foreach (float dx in new[] { 1f, 3f, 6f, 9f, 11f, 20f })
        {
            bool ok = w.Warp(new Vector3(9.5f + dx, 0f, 0f));
            ProbeLog.Value("warp" + Name(dx) + ".ok", ok);
            ProbeLog.Value("warp" + Name(dx) + ".onMesh", w.isOnNavMesh);
            ProbeLog.Value("warp" + Name(dx) + ".x", w.nextPosition.x);
        }
        yield break;
    }

    const int BigType = 1479372276;

    /// <summary>The reach again for an agent type with a larger radius and height (project settings
    /// "Big": radius 2, height 4), and for default-type agents whose own radius and height differ:
    /// whether the distance an agent is still placed from the NavMesh scales with the type, the
    /// agent's radius or its height.</summary>
    IEnumerator SnapReachType()
    {
        var big = NavMesh.GetSettingsByID(BigType);
        ProbeLog.Value("big.radius", big.agentRadius);
        ProbeLog.Value("big.height", big.agentHeight);
        var sources = new List<NavMeshBuildSource> { Source(new Vector3(0f, -0.05f, 0f), new Vector3(28f, 0.1f, 28f), 0, 0f) };
        var bounds = new Bounds(Vector3.zero, new Vector3(32f, 10f, 32f));
        NavMesh.AddNavMeshData(NavMeshBuilder.BuildNavMeshData(big, sources, bounds, Vector3.zero, Quaternion.identity));
        NavMesh.AddNavMeshData(NavMeshBuilder.BuildNavMeshData(NavMesh.GetSettingsByID(0), sources, bounds, Vector3.zero, Quaternion.identity));
        yield return Frames(1);
        foreach (var (label, type, radius, height) in new[]
        {
            ("bigtype", BigType, 0.5f, 2f), ("r2h2", 0, 2f, 2f), ("r05h4", 0, 0.5f, 4f), ("r2h4", 0, 2f, 4f), ("r1h2", 0, 1f, 2f),
        })
        {
            int n = 0;
            foreach (float dx in new[] { 0f, 8f, 9f, 10f, 11f, 12f, 19f, 20f, 21f, 22f, 38f, 40f, 42f, 50f })
            {
                var go = new GameObject("side");
                go.SetActive(false);
                go.transform.position = new Vector3(14f + dx, 0f, -8f + (n % 4) * 5f);
                var agent = go.AddComponent<NavMeshAgent>();
                agent.agentTypeID = type;
                agent.radius = radius;
                agent.height = height;
                go.SetActive(true);
                string k = label + ".side" + Name(dx);
                ProbeLog.Value(k + ".onMesh", agent.isOnNavMesh);
                n++;
                Destroy(go);
            }
            n = 0;
            foreach (float dy in new[] { 4f, 7f, 8f, 10f, 14f, 15f, 16f, 20f, 29f, 30f, 31f, 40f, -7f, -8f, -15f, -16f, -30f })
            {
                var go = new GameObject("up");
                go.SetActive(false);
                go.transform.position = new Vector3(-8f + (n % 4) * 5f, dy, 4f + (n / 4) * 3f);
                var agent = go.AddComponent<NavMeshAgent>();
                agent.agentTypeID = type;
                agent.radius = radius;
                agent.height = height;
                go.SetActive(true);
                string k = label + ".up" + Name(dy);
                ProbeLog.Value(k + ".onMesh", agent.isOnNavMesh);
                n++;
                Destroy(go);
            }
        }
    }

    /// <summary>Warp to positions above the floor, off it, and the same position twice.</summary>
    IEnumerator SnapWarp()
    {
        Level(10f);
        yield return Frames(1);
        var go = new GameObject("warp");
        go.transform.position = new Vector3(-8f, 0f, 0f);
        var agent = go.AddComponent<NavMeshAgent>();
        yield return Frames(1);
        int n = 0;
        foreach (var target in new[]
        {
            new Vector3(-4f, 1.0f, 0f), new Vector3(0f, -0.4f, 0f), new Vector3(4f, 0f, 3f), new Vector3(4f, 1.5f, 3f),
            new Vector3(12.3f, 0f, 0f), new Vector3(9.8f, 0.7f, 0f), new Vector3(9.8f, 0.7f, 0f),
        })
        {
            string k = "w" + n++;
            bool ok = agent.Warp(target);
            ProbeLog.Value(k + ".ok", ok);
            Log(k + ".warped", agent);
            Watch(new[] { (k, agent) });
            yield return null;
            Log(k + ".f1", agent);
            yield return null;
            Log(k + ".f2", agent);
        }
        // Warp while the agent has a path, then the next frames.
        agent.Warp(new Vector3(-8f, 1.1f, 0f));
        agent.SetDestination(new Vector3(8f, 0f, 0f));
        yield return null;
        Log("walk.f1", agent);
        agent.Warp(new Vector3(-2f, 0.8f, 1f));
        Log("walk.warped", agent);
        yield return null;
        Log("walk.f2", agent);
        ProbeLog.Value("walk.hasPath", agent.hasPath);
        ProbeLog.Value("walk.pending", agent.pathPending);
    }

    /// <summary>The first SetDestination, a destination with no path, and a moving agent's height:
    /// when the transform moves onto the NavMesh.</summary>
    IEnumerator SnapDestination()
    {
        Level(10f, new Part(0f, 0f, 2f, 6f, Blocked));
        yield return Frames(1);
        var made = new List<(string, NavMeshAgent)>();
        float[] heights = { 0f, 0.8f, 1.5f };
        for (int i = 0; i < heights.Length; i++)
        {
            string k = "h" + Name(heights[i]);
            var go = new GameObject(k);
            go.transform.position = new Vector3(-8f, heights[i], -6f + i * 3f);
            var agent = go.AddComponent<NavMeshAgent>();
            made.Add((k, agent));
            Log(k + ".added", agent);
        }
        yield return null;
        foreach (var (k, agent) in made) Log(k + ".idle1", agent);
        yield return null;
        foreach (var (k, agent) in made) Log(k + ".idle2", agent);
        for (int i = 0; i < made.Count; i++)
        {
            var (k, agent) = made[i];
            bool ok = agent.SetDestination(new Vector3(8f, 0f, -6f + i * 3f));
            ProbeLog.Value(k + ".setDestination", ok);
            Log(k + ".dest", agent);
            ProbeLog.Value(k + ".pending", agent.pathPending);
        }
        for (int f = 1; f <= 6; f++)
        {
            yield return null;
            foreach (var (k, agent) in made) Log(k + ".m" + f, agent);
        }
    }
    // ------------------------------------------------------------------ transform synchronisation

    /// <summary>One standing agent per lane z, at x = -6 on a plain floor.</summary>
    static NavMeshAgent Lane(string name, float z)
    {
        var go = new GameObject(name);
        go.transform.position = new Vector3(-6f, 0f, z);
        return go.AddComponent<NavMeshAgent>();
    }

    static void Moved(NavMeshAgent agent, float dx, float y = 0f)
    {
        var p = agent.transform.position;
        agent.transform.position = new Vector3(p.x + dx, y, p.z);
    }

    /// <summary>updatePosition turned off, the transform or the simulation moved meanwhile (in
    /// Update or LateUpdate), then turned on again: where the transform and nextPosition are right
    /// after, in that LateUpdate and in the next frame. Then transforms moved by script with
    /// updatePosition on, in Update and in LateUpdate: when they are put on the NavMesh.</summary>
    IEnumerator SyncUpdatePosition()
    {
        Level(12f);
        yield return Frames(1);
        var a = Lane("a", -10f);   // transform moved in Update while off
        var b = Lane("b", -8f);    // transform moved in LateUpdate while off
        var c = Lane("c", -6f);    // transform and nextPosition moved while off
        var d = Lane("d", -4f);    // walking while off, transform untouched
        var e = Lane("e", -2f);    // moved while off, turned on, moved again in the same Update
        var f = Lane("f", 0f);     // moved while on, turned off at once, moved again while off
        var g = Lane("g", 2f);     // on: moved in LateUpdate above the floor
        var h = Lane("h", 4f);     // on: moved in Update above the floor
        var i = Lane("i", 6f);     // off: moved above the floor, then on
        var all = new[] { ("a", a), ("b", b), ("c", c), ("d", d), ("e", e), ("f", f), ("g", g), ("h", h), ("i", i) };
        yield return Frames(2);
        d.SetDestination(new Vector3(10f, 0f, -4f));
        yield return Frames(15);

        // Frame 0: turned off and moved.
        foreach (var x in new[] { a, b, c, d, e, i }) x.updatePosition = false;
        Moved(a, 3f);
        m_LateActions.Add(() => Moved(b, 3f));
        Moved(c, 3f);
        c.nextPosition = new Vector3(-4f, 0f, -6f);
        Moved(e, 3f);
        Moved(f, 3f);
        f.updatePosition = false;
        Moved(f, 2f);
        Moved(h, 2f, 0.8f);
        m_LateActions.Add(() => Moved(g, 2f, 0.8f));
        Moved(i, 2f, 0.8f);
        foreach (var (k, x) in all) Log(k + ".off", x);
        Watch(all);
        yield return null;
        foreach (var (k, x) in all) Log(k + ".f1", x);
        yield return null;
        foreach (var (k, x) in all) Log(k + ".f2", x);

        // Frame 3: turned on again.
        foreach (var x in new[] { a, b, c, d, e, f, i }) x.updatePosition = true;
        foreach (var (k, x) in all) Log(k + ".on", x);
        Moved(e, 1f);
        Log("e.movedOn", e);
        var again = new List<(string, NavMeshAgent)>();
        foreach (var (k, x) in all) again.Add((k + ".on", x));
        Watch(again);
        for (int n = 1; n <= 3; n++)
        {
            yield return null;
            foreach (var (k, x) in all) Log(k + ".after" + n, x);
        }
    }

    // ------------------------------------------------------------------ links over a gap

    /// <summary>The agents earlier scenarios left standing, gone before a link scenario (so its
    /// agents avoid no one).</summary>
    static void ClearAgents()
    {
        foreach (var agent in FindObjectsByType<NavMeshAgent>(FindObjectsSortMode.None))
            DestroyImmediate(agent.gameObject);
    }

    /// <summary>The floor (agent type 0, and the big type) cut by a 2 m strip at x = 0 that only
    /// links cross, plus any further parts.</summary>
    static void Gap(int agentType, params Part[] parts)
    {
        var all = new List<Part> { new Part(0f, 0f, 2f, 40f, Blocked) };
        all.AddRange(parts);
        var sources = new List<NavMeshBuildSource>
        {
            Source(new Vector3(0f, -0.05f, 0f), new Vector3(28f, 0.1f, 28f), 0, 0f),
        };
        foreach (var p in all)
            sources.Add(Source(new Vector3(p.Center.x + Off.x, 0.5f, p.Center.z + Off.y), new Vector3(p.Size.x, 1f, p.Size.z), p.Area, p.Yaw));
        var bounds = new Bounds(Vector3.zero, new Vector3(32f, 10f, 32f));
        NavMesh.AddNavMeshData(NavMeshBuilder.BuildNavMeshData(NavMesh.GetSettingsByID(agentType), sources, bounds, Vector3.zero, Quaternion.identity));
    }

    static NavMeshLinkInstance Link(Vector3 start, Vector3 end, int agentType = 0, float width = 0f)
    {
        var data = new NavMeshLinkData
        {
            startPosition = start,
            endPosition = end,
            width = width,
            bidirectional = true,
            costModifier = -1f,
            area = 0,
            agentTypeID = agentType,
        };
        return NavMesh.AddLink(data);
    }

    static void TypedPath(string key, Vector3 a, Vector3 b, int agentType)
    {
        var filter = new NavMeshQueryFilter { agentTypeID = agentType, areaMask = NavMesh.AllAreas };
        var path = new NavMeshPath();
        bool ok = NavMesh.CalculatePath(a, b, filter, path);
        ProbeLog.Value(key + ".ok", ok);
        ProbeLog.Value(key + ".status", path.status.ToString());
        var corners = path.corners;
        ProbeLog.Value(key + ".n", corners.Length);
        for (int i = 0; i < corners.Length; i++) ProbeLog.Value(key + ".c" + i, corners[i]);
    }

    /// <summary>How far from the NavMesh a link's end may lie and still connect: link ends at
    /// distances either side of the agent radius (0.5 m for type 0, 2 m for the big type) in x,
    /// and above the floor either side of the climb (0.75 m), each crossed by a path.</summary>
    IEnumerator LinkSnap()
    {
        ClearAgents();
        yield return null;
        Gap(0);
        Gap(BigType);
        LogMesh();
        var links = new List<NavMeshLinkInstance>();
        // The NavMesh ends at x = -1.5 and 1.667 for type 0, at -3.333 and 3.333 for the big type.
        foreach (var (name, x0, x1, y, z, type) in new[]
        {
            ("r05in", -1.1f, 1.267f, 0f, -10f, 0), ("r05out", -0.95f, 1.117f, 0f, -6f, 0),
            ("climbin", -1.7f, 1.9f, 0.6f, -2f, 0), ("climbout", -1.7f, 1.9f, 0.95f, 2f, 0),
            ("r2in", -1.633f, 1.633f, 0f, 6f, BigType), ("r2out", -1.233f, 1.233f, 0f, 10f, BigType),
        })
        {
            links.Add(Link(new Vector3(x0, y, z), new Vector3(x1, y, z), type));
            yield return Frames(1);
            TypedPath(name, new Vector3(-8f, 0f, z), new Vector3(8f, 0f, z), type);
        }
        foreach (var l in links) NavMesh.RemoveLink(l);
    }

    /// <summary>A 4 m wide link over the gap: paths straight across it at several lateral offsets
    /// (inside it, beyond its width), and agents crossing it (the link's ends they are given and
    /// cross between); a second one whose start lies partly off the NavMesh (a hole beside the
    /// gap covers the start for z above about 6), so a crossing there is held to the part over
    /// the NavMesh.</summary>
    IEnumerator LinkWide()
    {
        ClearAgents();
        yield return null;
        Gap(0, new Part(-2.6f, 11f, 3f, 9f, Blocked));
        LogMesh();
        var a = Link(new Vector3(-1.7f, 0f, -6f), new Vector3(1.7f, 0f, -6f), 0, 4f);
        var b = Link(new Vector3(-1.7f, 0f, 6f), new Vector3(1.7f, 0f, 6f), 0, 4f);
        yield return Frames(1);
        foreach (float dz in new[] { 0f, 1.2f, -1.7f, 3f })
            Path("a" + Name(dz), new Vector3(-8f, 0f, -6f + dz), new Vector3(8f, 0f, -6f + dz));
        foreach (float dz in new[] { -1.2f, 0f, 1.2f })
            Path("b" + Name(dz), new Vector3(-8f, 0f, 6f + dz), new Vector3(8f, 0f, 6f + dz));
        // One agent at a time, so they do not avoid each other.
        foreach (var (name, z) in new[] { ("ga1.2", -4.8f), ("ga3", -3f), ("gb1.2", 7.2f) })
        {
            var go = new GameObject(name);
            go.transform.position = new Vector3(-6f, 0f, z);
            var agent = go.AddComponent<NavMeshAgent>();
            agent.SetDestination(new Vector3(6f, 0f, z));
            yield return Frames(2);
            var next = agent.nextOffMeshLinkData;
            ProbeLog.Value(name + ".next.valid", next.valid);
            ProbeLog.Value(name + ".next.start", next.startPos);
            ProbeLog.Value(name + ".next.end", next.endPos);
            for (int f = 0; f < 200 && !agent.isOnOffMeshLink; f++) yield return null;
            var cur = agent.currentOffMeshLinkData;
            ProbeLog.Value(name + ".cur.start", cur.startPos);
            ProbeLog.Value(name + ".cur.end", cur.endPos);
            ProbeLog.Value(name + ".cur.at", agent.nextPosition);
            yield return Frames(120);
            ProbeLog.Value(name + ".end", agent.nextPosition);
            Destroy(go);
            yield return Frames(1);
        }
        NavMesh.RemoveLink(a);
        NavMesh.RemoveLink(b);
    }

    /// <summary>A 4 m wide link whose ends lie 0.2 m off the NavMesh across the gap (inside it), and
    /// a path over the gap: whether a wide end attaches to the NavMesh near it.</summary>
    IEnumerator LinkWideOff()
    {
        ClearAgents();
        yield return null;
        Gap(0);
        LogMesh();
        var link = Link(new Vector3(-1.3f, 0f, 0f), new Vector3(1.467f, 0f, 0f), 0, 4f);
        yield return Frames(1);
        Path("off", new Vector3(-8f, 0f, 0.5f), new Vector3(8f, 0f, 0.5f));
        NavMesh.RemoveLink(link);
    }

    /// <summary>A stale partial path searched again (autoRepath): three agents walk to the gap,
    /// each over its own inactive link; at frame 30 the links open. "near" (autoRepath on) and
    /// "off" (autoRepath off) start 4.5 m from the gap, "far" 10.5 m; each frame logs the path's
    /// status and isPathStale.</summary>
    IEnumerator LinkRepath()
    {
        ClearAgents();
        yield return null;
        Gap(0);
        LogMesh();
        var lanes = new[] { ("near", -8f, true, -6f), ("off", 0f, false, -6f), ("far", 8f, true, -12f) };
        var links = new List<NavMeshLinkInstance>();
        var agents = new List<(string, NavMeshAgent)>();
        foreach (var (name, z, repath, x) in lanes)
        {
            var link = Link(new Vector3(-1.7f, 0f, z), new Vector3(1.9f, 0f, z));
            NavMesh.SetLinkActive(link, false);
            links.Add(link);
            var go = new GameObject(name);
            go.transform.position = new Vector3(x, 0f, z);
            var agent = go.AddComponent<NavMeshAgent>();
            agent.autoRepath = repath;
            agent.SetDestination(new Vector3(8f, 0f, z));
            agents.Add((name, agent));
        }
        for (int f = 1; f <= 160; f++)
        {
            if (f == 30)
                foreach (var link in links) NavMesh.SetLinkActive(link, true);
            yield return null;
            foreach (var (name, agent) in agents)
                ProbeLog.Value(name + ".f" + f, agent.pathStatus + " " + agent.isPathStale);
        }
        foreach (var (_, agent) in agents) Destroy(agent.gameObject);
        foreach (var link in links) NavMesh.RemoveLink(link);
    }

    /// <summary>A 4 m wide link over the gap whose ends cross the NavMesh's tile edge at z = 0 (its
    /// middle at z = 0.3): paths across it either side of the edge, and an agent crossing it below
    /// the edge.</summary>
    IEnumerator LinkWideTile()
    {
        ClearAgents();
        yield return null;
        Gap(0);
        LogMesh();
        var link = Link(new Vector3(-1.7f, 0f, 0.3f), new Vector3(1.7f, 0f, 0.3f), 0, 4f);
        yield return Frames(1);
        foreach (float z in new[] { 1.5f, -1.2f })
            Path("t" + Name(z), new Vector3(-8f, 0f, z), new Vector3(8f, 0f, z));
        var go = new GameObject("tile");
        go.transform.position = new Vector3(-6f, 0f, -1.2f);
        var agent = go.AddComponent<NavMeshAgent>();
        agent.SetDestination(new Vector3(6f, 0f, -1.2f));
        yield return Frames(2);
        var next = agent.nextOffMeshLinkData;
        ProbeLog.Value("agent.next.valid", next.valid);
        ProbeLog.Value("agent.next.start", next.startPos);
        ProbeLog.Value("agent.next.end", next.endPos);
        yield return Frames(200);
        ProbeLog.Value("agent.end", agent.nextPosition);
        Destroy(go);
        NavMesh.RemoveLink(link);
    }

    /// <summary>Whether an agent takes a shortcut that opens away from its path: 5.33 m tiles; a
    /// wall at x = 0 from z = -14 to 9 with a gap at z = -9.5 to -7 that a carving box closes; an
    /// agent from (-12, -12) to (12, -12) goes round the wall's north end. At frame 60 the box is
    /// disabled (the gap opens in tiles its path does not cross); every 10 frames the agent's
    /// position, corners and remaining distance.</summary>
    IEnumerator CarveShortcut()
    {
        ClearAgents();
        yield return null;
        var settings = NavMesh.GetSettingsByID(0);
        settings.overrideTileSize = true;
        settings.tileSize = 32;
        var sources = new List<NavMeshBuildSource>
        {
            Source(new Vector3(Off.x, -0.05f, Off.y), new Vector3(28f, 0.1f, 28f), 0, 0f),
            Source(new Vector3(Off.x, 0.5f, -11.75f + Off.y), new Vector3(1f, 1f, 4.5f), Blocked, 0f),
            Source(new Vector3(Off.x, 0.5f, 1f + Off.y), new Vector3(1f, 1f, 16f), Blocked, 0f),
        };
        NavMesh.AddNavMeshData(NavMeshBuilder.BuildNavMeshData(settings, sources, new Bounds(Vector3.zero, new Vector3(32f, 10f, 32f)), Vector3.zero, Quaternion.identity));
        var carver = Carver(Off.x, -8.25f + Off.y, new Vector3(1f, 1f, 3f));
        yield return Frames(4);
        var go = new GameObject("walker");
        go.transform.position = new Vector3(-12f, 0f, -12f);
        var agent = go.AddComponent<NavMeshAgent>();
        agent.SetDestination(new Vector3(12f, 0f, -12f));
        for (int f = 1; f <= 260; f++)
        {
            if (f == 60) carver.enabled = false;
            yield return null;
            if (f % 10 != 0) continue;
            ProbeLog.Value("f" + f + ".at", agent.nextPosition);
            ProbeLog.Value("f" + f + ".corners", agent.path.corners.Length);
            ProbeLog.Value("f" + f + ".stale", agent.isPathStale);
            ProbeLog.Value("f" + f + ".remaining", agent.remainingDistance);
        }
        Destroy(go);
        Destroy(carver.gameObject);
    }

    /// <summary>A 4 m wide link from the floor (y = 0) up to a platform 1.5 m higher across a 2 m
    /// gap, crossed by oblique paths: where a path's crossing points onto and off the link lie when
    /// the path climbs as it crosses.</summary>
    IEnumerator LinkSlope()
    {
        ClearAgents();
        yield return null;
        var sources = new List<NavMeshBuildSource>
        {
            Source(new Vector3(-7.5f + Off.x, -0.05f, Off.y), new Vector3(13f, 0.1f, 28f), 0, 0f),
            Source(new Vector3(7.5f + Off.x, 0.75f, Off.y), new Vector3(13f, 1.5f, 28f), 0, 0f),
        };
        NavMesh.AddNavMeshData(NavMeshBuilder.BuildNavMeshData(NavMesh.GetSettingsByID(0), sources, new Bounds(Vector3.zero, new Vector3(32f, 10f, 32f)), Vector3.zero, Quaternion.identity));
        LogMesh();
        var link = Link(new Vector3(-1.7f, 0f, 0.4f), new Vector3(1.9f, 1.5f, 0.4f), 0, 4f);
        yield return Frames(1);
        Path("up", new Vector3(-8f, 0f, -1.8f), new Vector3(8f, 1.5f, 1.9f));
        Path("down", new Vector3(8f, 1.5f, -1.2f), new Vector3(-8f, 0f, 1.9f));
        NavMesh.RemoveLink(link);
    }

    /// <summary>The NavMesh is at (x, z) on the floor: a sample within 5 cm of it.</summary>
    static bool OnFloor(float x, float z) => NavMesh.SamplePosition(new Vector3(x, 0.0667f, z), out _, 0.05f, NavMesh.AllAreas);

    /// <summary>Carving rules: capsule holes (upright, turned 22.5 degrees, lying on its side, made
    /// in the reverse order of their places), two holes round one centre (the smaller made first),
    /// a hole with corners sharper than a right angle, a box of no width or depth, which boxes
    /// above or below the floor carve (bottom within or beyond the agent height above it, top
    /// within the climb below it), when turning or scaling a stationary-only box counts as moving
    /// (the hole goes, then comes back once it stands still) for boxes of other sizes and scales,
    /// a stationary-only box resized, one that keeps creeping after a move, and one moving while
    /// its size is set every frame.</summary>
    IEnumerator CarveRules()
    {
        ClearAgents();
        yield return null;
        Level(14f);
        yield return Frames(2);
        var made = new List<GameObject>();
        NavMeshObstacle Make(Vector3 at, NavMeshObstacleShape shape, Vector3 size, float yaw, float roll, bool stationary)
        {
            var go = new GameObject("rule");
            go.transform.SetPositionAndRotation(at, Quaternion.Euler(0f, yaw, roll));
            var o = go.AddComponent<NavMeshObstacle>();
            o.shape = shape;
            if (shape == NavMeshObstacleShape.Capsule)
            {
                o.radius = size.x;
                o.height = size.y;
            }
            else o.size = size;
            o.carving = true;
            o.carveOnlyStationary = stationary;
            made.Add(go);
            return o;
        }
        // Capsules: radius 1, lying along x, turned, upright (made from the largest z down).
        Make(new Vector3(-8f, 1f, 8f), NavMeshObstacleShape.Capsule, new Vector3(1f, 4f, 0f), 0f, 90f, false);
        Make(new Vector3(-8f, 1f, 0f), NavMeshObstacleShape.Capsule, new Vector3(1f, 2f, 0f), 22.5f, 0f, false);
        Make(new Vector3(-8f, 1f, -8f), NavMeshObstacleShape.Capsule, new Vector3(1f, 2f, 0f), 0f, 0f, false);
        // Round one centre: a 1 m box, then a capsule of radius 1.2 round it.
        Make(new Vector3(-3f, 0.5f, 11f), NavMeshObstacleShape.Box, Vector3.one, 0f, 0f, false);
        Make(new Vector3(-3f, 0.5f, 11f), NavMeshObstacleShape.Capsule, new Vector3(1.2f, 2f, 0f), 0f, 0f, false);
        // No width or depth: one point from above.
        Make(new Vector3(-3.5f, 0.5f, 0f), NavMeshObstacleShape.Box, new Vector3(0f, 1f, 0f), 0f, 0f, false);
        // Heights (agent height 2, climb 0.75): top 0.3 below the floor; bottom 1.9 and 2.1 above.
        Make(new Vector3(0f, -0.8f, -8f), NavMeshObstacleShape.Box, Vector3.one, 0f, 0f, false);
        Make(new Vector3(0f, 2.4f, 0f), NavMeshObstacleShape.Box, Vector3.one, 0f, 0f, false);
        Make(new Vector3(0f, 2.6f, 8f), NavMeshObstacleShape.Box, Vector3.one, 0f, 0f, false);
        // A flat square tilted 60 degrees about its diagonal: a rhombus from above, its corners at
        // the long diagonal turning by about 127 degrees (sharper than the octagon's 45).
        var tilted = Make(new Vector3(8f, 0.5f, 0f), NavMeshObstacleShape.Box, new Vector3(3f, 0.01f, 3f), 0f, 0f, false);
        tilted.transform.rotation = Quaternion.AngleAxis(60f, Vector3.right) * Quaternion.Euler(0f, 45f, 0f);
        // Stationary-only boxes to turn by 5.7 degrees and to scale by 8 % (threshold 0.1), and
        // controls turned by 3 degrees and scaled by 4 % (under it).
        var turned = Make(new Vector3(8f, 0.5f, -6f), NavMeshObstacleShape.Box, Vector3.one, 0f, 0f, true);
        var scaled = Make(new Vector3(8f, 0.5f, 6f), NavMeshObstacleShape.Box, Vector3.one, 0f, 0f, true);
        var turnedLess = Make(new Vector3(8f, 0.5f, -11f), NavMeshObstacleShape.Box, Vector3.one, 0f, 0f, true);
        var scaledLess = Make(new Vector3(8f, 0.5f, 11f), NavMeshObstacleShape.Box, Vector3.one, 0f, 0f, true);
        // The same 3 degree turn of a 2 m box, and of a 0.5 m box at scale 2.
        var turnedLarge = Make(new Vector3(-8f, 1f, -12f), NavMeshObstacleShape.Box, Vector3.one * 2f, 0f, 0f, true);
        var turnedScaled = Make(new Vector3(-8f, 0.5f, 12f), NavMeshObstacleShape.Box, Vector3.one * 0.5f, 0f, 0f, true);
        turnedScaled.transform.localScale = Vector3.one * 2f;
        // Stationary-only: one to resize from 1 to 2 m, one to move 0.2 m and then 5 mm a frame.
        var resized = Make(new Vector3(-3.5f, 0.5f, -4f), NavMeshObstacleShape.Box, Vector3.one, 10f, 0f, true);
        var creeping = Make(new Vector3(-3.5f, 0.5f, 4f), NavMeshObstacleShape.Box, Vector3.one, 0f, 0f, true);
        // Stationary-only: one moving 5 cm a frame while its size is set (to the same) every frame,
        // and a 2 m box to scale by 4 % (a 1 m box's 4 % does not count).
        var reshaping = Make(new Vector3(3f, 0.5f, 3f), NavMeshObstacleShape.Box, Vector3.one, 0f, 0f, true);
        var scaledLarge = Make(new Vector3(3f, 1f, -8f), NavMeshObstacleShape.Box, Vector3.one * 2f, 0f, 0f, true);
        yield return Frames(4);
        LogPolygons("poly");
        ProbeLog.Value("below", OnFloor(0f, -8f));
        ProbeLog.Value("float1.9", OnFloor(0f, 0f));
        ProbeLog.Value("float2.1", OnFloor(0f, 8f));
        ProbeLog.Value("zero", OnFloor(-3.5f, 0f));
        turned.transform.rotation = Quaternion.Euler(0f, 5.7f, 0f);
        scaled.transform.localScale = Vector3.one * 1.08f;
        turnedLess.transform.rotation = Quaternion.Euler(0f, 3f, 0f);
        scaledLess.transform.localScale = Vector3.one * 1.04f;
        turnedLarge.transform.rotation = Quaternion.Euler(0f, 3f, 0f);
        turnedScaled.transform.rotation = Quaternion.Euler(0f, 3f, 0f);
        resized.size = Vector3.one * 2f;
        creeping.transform.position += new Vector3(0.2f, 0f, 0f);
        scaledLarge.transform.localScale = Vector3.one * 1.04f;
        for (int f = 1; f <= 40; f++)
        {
            yield return null;
            ProbeLog.Value("f" + f + ".turnedLarge", OnFloor(-8f, -12f));
            ProbeLog.Value("f" + f + ".turnedScaled", OnFloor(-8f, 12f));
            // Resized: its centre, and 1.2 m off it (on the floor round 1 m, in the hole of 2 m).
            ProbeLog.Value("f" + f + ".resized", OnFloor(-3.5f, -4f));
            ProbeLog.Value("f" + f + ".resizedEdge", OnFloor(-2.3f, -4f));
            ProbeLog.Value("f" + f + ".creeping", OnFloor(creeping.transform.position.x, 4f));
            creeping.transform.position += new Vector3(0.005f, 0f, 0f);
            ProbeLog.Value("f" + f + ".reshaping", OnFloor(3f, reshaping.transform.position.z));
            ProbeLog.Value("f" + f + ".scaledLarge", OnFloor(3f, -8f));
            reshaping.transform.position += new Vector3(0f, 0f, 0.05f);
            reshaping.size = Vector3.one;
            ProbeLog.Value("f" + f + ".turned", OnFloor(8f, -6f));
            ProbeLog.Value("f" + f + ".scaled", OnFloor(8f, 6f));
            ProbeLog.Value("f" + f + ".turned3", OnFloor(8f, -11f));
            ProbeLog.Value("f" + f + ".scaled4", OnFloor(8f, 11f));
        }
        foreach (var go in made) Destroy(go);
        yield return Frames(2);
    }

    static string P(Vector3 v) => Name(v.x) + "," + Name(v.y) + "," + Name(v.z);

    /// <summary>Which NavMesh a query starts from at a point over a floor and just before the edge of
    /// a platform 1.5 m over it (two NavMeshes: the floor runs on under the platform): 1 m up (the
    /// platform is nearer than the floor, but not by the agent climb) and 1.9 m up (the platform is
    /// nearer by more than the climb). SamplePosition, both ends of a path, a raycast towards the
    /// open floor and the closest edge.</summary>
    IEnumerator NearestSides()
    {
        ClearAgents();
        yield return null;
        var settings = NavMesh.GetSettingsByID(0);
        var bounds = new Bounds(Vector3.zero, new Vector3(16f, 10f, 16f));
        var floor = new List<NavMeshBuildSource> { Source(new Vector3(Off.x, -0.05f, Off.y), new Vector3(12f, 0.1f, 12f), 0, 0f) };
        var platform = new List<NavMeshBuildSource> { Source(new Vector3(Off.x, 0.75f, 3f + Off.y), new Vector3(6f, 1.5f, 4f), 0, 0f) };
        NavMesh.AddNavMeshData(NavMeshBuilder.BuildNavMeshData(settings, floor, bounds, Vector3.zero, Quaternion.identity));
        NavMesh.AddNavMeshData(NavMeshBuilder.BuildNavMeshData(settings, platform, bounds, Vector3.zero, Quaternion.identity));
        yield return Frames(2);
        // The platform's edge facing the floor's middle.
        bool onEdge = NavMesh.SamplePosition(new Vector3(0f, 1.6f, 0.5f), out var edgeHit, 1.5f, NavMesh.AllAreas);
        ProbeLog.Value("edge", onEdge ? P(edgeHit.position) : "none");
        float edge = onEdge ? edgeHit.position.z : 1.5f;
        var away = new Vector3(0f, 0f, -4f);
        foreach (float y in new[] { 1f, 1.9f })
        foreach (float back in new[] { 0.2f, 0.3f, 0.4f })
        foreach (float x in new[] { 0f, 1.1f })
        {
            var at = new Vector3(x, y, edge - back);
            string key = "y" + Name(y) + ".b" + Name(back) + ".x" + Name(x);
            ProbeLog.Value(key + ".sample", NavMesh.SamplePosition(at, out var hit, 2.5f, NavMesh.AllAreas) ? P(hit.position) : "none");
            var path = new NavMeshPath();
            NavMesh.CalculatePath(at, away, NavMesh.AllAreas, path);
            ProbeLog.Value(key + ".from", path.status + " " + (path.corners.Length > 0 ? P(path.corners[0]) : "-"));
            var back2 = new NavMeshPath();
            NavMesh.CalculatePath(away, at, NavMesh.AllAreas, back2);
            ProbeLog.Value(key + ".to", back2.status + " " + (back2.corners.Length > 0 ? P(back2.corners[back2.corners.Length - 1]) : "-"));
            bool blocked = NavMesh.Raycast(at, at + new Vector3(0f, 0f, -3f), out var ray, NavMesh.AllAreas);
            ProbeLog.Value(key + ".ray", blocked + " " + P(ray.position));
            ProbeLog.Value(key + ".closestEdge", NavMesh.FindClosestEdge(at, out var closest, NavMesh.AllAreas) ? P(closest.position) : "none");
        }
    }

    /// <summary>A NavMesh of 5.33 m tiles (4 x 4: a 16 m floor with two walls) added four times:
    /// where it was built, moved off the tile grid, moved and turned 30 degrees, moved and turned
    /// 90 degrees. On each,
    /// in its own frame: SamplePosition over a grid of points (inside every tile, next to tile
    /// edges, past the floor's edge), rays and paths across tiles and round the walls, and an agent
    /// walking across tiles.</summary>
    IEnumerator PlaceMoved()
    {
        ClearAgents();
        yield return null;
        var settings = NavMesh.GetSettingsByID(0);
        settings.overrideTileSize = true;
        settings.tileSize = 32;
        var sources = new List<NavMeshBuildSource>
        {
            Source(new Vector3(Off.x, -0.05f, Off.y), new Vector3(16f, 0.1f, 16f), 0, 0f),
            Source(new Vector3(-2.5f + Off.x, 0.5f, -2f + Off.y), new Vector3(0.6f, 1f, 9f), Blocked, 0f),
            Source(new Vector3(2.8f + Off.x, 0.5f, 3f + Off.y), new Vector3(7f, 1f, 0.6f), Blocked, 0f),
        };
        var data = NavMeshBuilder.BuildNavMeshData(settings, sources, new Bounds(Vector3.zero, new Vector3(20f, 10f, 20f)), Vector3.zero, Quaternion.identity);
        var poses = new[]
        {
            ("o", Vector3.zero, Quaternion.identity),
            ("m", new Vector3(31.3f, 0.4f, -7.9f), Quaternion.identity),
            ("r30", new Vector3(-40.2f, 0f, 3.7f), Quaternion.Euler(0f, 30f, 0f)),
            ("r90", new Vector3(5.1f, -0.3f, 47.6f), Quaternion.Euler(0f, 90f, 0f)),
        };
        foreach (var (_, pos, rot) in poses) NavMesh.AddNavMeshData(data, pos, rot);
        yield return Frames(2);
        var grid = new[] { -7.6f, -5.5f, -2.6f, -0.1f, 2.75f, 5.2f, 7.7f, 8.3f };
        foreach (var (name, pos, rot) in poses)
        {
            Vector3 W(float x, float y, float z) => pos + rot * new Vector3(x, y, z);
            foreach (float x in grid)
            foreach (float z in grid)
            {
                bool found = NavMesh.SamplePosition(W(x, 0.4f, z), out var hit, 1f, NavMesh.AllAreas);
                ProbeLog.Value(name + ".s" + Name(x) + "_" + Name(z), found ? P(hit.position) : "none");
            }
            foreach (var (ray, a, b) in new[]
            {
                ("ray0", W(-7f, 0f, -7f), W(7f, 0f, 7f)),
                ("ray1", W(-7f, 0f, 1f), W(7f, 0f, 1f)),
                ("ray2", W(4f, 0f, -7f), W(4f, 0f, 7f)),
                ("ray3", W(-7f, 0f, 6f), W(7f, 0f, 7.5f)),
            })
            {
                bool blocked = NavMesh.Raycast(a, b, out var rh, NavMesh.AllAreas);
                ProbeLog.Value(name + "." + ray, blocked + " " + P(rh.position) + " " + Name(rh.distance) + " " + P(rh.normal));
            }
            Path(name + ".p0", W(-7f, 0f, -6f), W(6.5f, 0f, 6.5f));
            Path(name + ".p1", W(-6f, 0f, 7f), W(6f, 0f, -7f));
            Path(name + ".p2", W(7f, 0f, 1f), W(-7f, 0f, 1.5f));
            var go = new GameObject("walker." + name);
            go.transform.position = W(-6.5f, 0f, -6.5f);
            var agent = go.AddComponent<NavMeshAgent>();
            agent.SetDestination(W(6.5f, 0f, 6.5f));
            for (int f = 1; f <= 300; f++)
            {
                yield return null;
                if (f % 50 != 0) continue;
                ProbeLog.Value(name + ".walk.f" + f, agent.nextPosition);
            }
            ProbeLog.Value(name + ".walk.status", agent.pathStatus.ToString());
            Destroy(go);
            yield return null;
        }
    }

    // ------------------------------------------------------------------ re-planning while walking

    /// <summary>An agent given a path (SetPath) searched without <paramref name="area"/>, which goes
    /// the long way round, with no avoidance (the agents of a scenario pass through each other).</summary>
    static NavMeshAgent Walker(string name, Vector3 from, Vector3 to, int area)
    {
        var path = new NavMeshPath();
        NavMesh.CalculatePath(from, to, NavMesh.AllAreas & ~(1 << area), path);
        ProbeLog.Value(name + ".given", path.corners.Length);
        var go = new GameObject(name);
        go.transform.position = from;
        var agent = go.AddComponent<NavMeshAgent>();
        agent.obstacleAvoidanceType = ObstacleAvoidanceType.NoObstacleAvoidance;
        agent.SetPath(path);
        return agent;
    }

    /// <summary>Where the agents are and how their path goes, every frame up to
    /// <paramref name="each"/>, then every tenth frame up to <paramref name="frames"/>; at frame
    /// <paramref name="again"/> the last agent is given the path round again, from where it is.</summary>
    IEnumerator Follow(NavMeshAgent[] agents, int each, int frames, int again = 0, int area = 0)
    {
        for (int f = 1; f <= frames; f++)
        {
            if (f == again)
            {
                var last = agents[agents.Length - 1];
                var path = new NavMeshPath();
                NavMesh.CalculatePath(last.nextPosition, last.pathEndPosition, NavMesh.AllAreas & ~(1 << area), path);
                last.SetPath(path);
                ProbeLog.Value(last.name + ".again", path.corners.Length);
            }
            yield return null;
            if (f > each && f % 10 != 0) continue;
            foreach (var agent in agents)
            {
                string key = agent.name + ".f" + f;
                ProbeLog.Value(key + ".at", agent.nextPosition);
                ProbeLog.Value(key + ".corners", agent.path.corners.Length);
                ProbeLog.Value(key + ".remaining", agent.remainingDistance);
                ProbeLog.Value(key + ".pending", agent.pathPending);
            }
        }
        foreach (var agent in agents) Destroy(agent.gameObject);
        yield return null;
    }

    /// <summary>A water strip (cost 1) with a way round its north end: agents given the path round
    /// it, searched without water, from where the strip's corners cannot be seen in one straight
    /// line. `vis` crosses the water (a straight way cheaper than through the next corner), `cost`
    /// weighs water at 10 (its own area cost), `mask` may not cross water (its area mask).</summary>
    IEnumerator ReplanVisibility()
    {
        ClearAgents();
        yield return null;
        NavMesh.SetAreaCost(Water, 1f);
        Level(8f, new Part(0f, -2.5f, 2f, 11f, Water));
        var from = new Vector3(-4f, 0f, -5f);
        var to = new Vector3(4f, 0f, -5f);
        var vis = Walker("vis", from, to, Water);
        var cost = Walker("cost", from, to, Water);
        cost.SetAreaCost(Water, 10f);
        var mask = Walker("mask", from, to, Water);
        mask.areaMask = NavMesh.AllAreas & ~(1 << Water);
        yield return Follow(new[] { vis, cost, mask }, 10, 200);
    }

    /// <summary>A wall whose south end is closed by mud (cost 1): agents given the path round its
    /// north end, searched without mud. `a` and `b` (both walking it) may go back through the mud,
    /// `mask` may not cross mud, `again` is given the path round again at frame 20. With
    /// <paramref name="strips"/>, water strips (cost 1) across the floor west of the wall cut it into
    /// many more polygons. With <paramref name="budget"/>, NavMesh.pathfindingIterationsPerFrame is
    /// that while `far` waits for a long path (SetDestination).</summary>
    IEnumerator ReplanTopology(bool strips, int budget = 0)
    {
        ClearAgents();
        yield return null;
        int iterations = NavMesh.pathfindingIterationsPerFrame;
        NavMesh.SetAreaCost(Water, 1f);
        NavMesh.SetAreaCost(Mud, 1f);
        var parts = new List<Part> { new Part(0f, -1f, 0.6f, 8f, Blocked), new Part(0f, -6.5f, 2f, 3f, Mud) };
        if (strips)
            for (int i = 0; i < 6; i++) parts.Add(new Part(-6.5f + i, -2f, 0.3f, 11f, Water));
        Level(8f, parts.ToArray());
        var to = new Vector3(4f, 0f, -6f);
        var a = Walker("a", new Vector3(-4.2f, 0f, -6f), to, Mud);
        var b = Walker("b", new Vector3(-4.2f, 0f, -4f), to, Mud);
        var mask = Walker("mask", new Vector3(-4.2f, 0f, -6f), to, Mud);
        mask.areaMask = NavMesh.AllAreas & ~(1 << Mud);
        var again = Walker("again", new Vector3(-4.2f, 0f, -2f), to, Mud);
        var walkers = new List<NavMeshAgent> { a, b, mask, again };
        if (budget > 0)
        {
            NavMesh.pathfindingIterationsPerFrame = budget;
            var go = new GameObject("far");
            go.transform.position = new Vector3(-7f, 0f, 7f);
            var far = go.AddComponent<NavMeshAgent>();
            far.obstacleAvoidanceType = ObstacleAvoidanceType.NoObstacleAvoidance;
            far.SetDestination(new Vector3(7f, 0f, -7f));
            walkers.Insert(0, far);
        }
        yield return Follow(walkers.ToArray(), 50, 250, 20, Mud);
        NavMesh.pathfindingIterationsPerFrame = iterations;
    }

    enum SeparationNeighbour { Empty, Capsule, Agent }
    enum CapsuleRoute { None, AlongZ, GrazeCap }

    /// <summary>Steering near a capsule or a stationary agent, including initial overlap.</summary>
    IEnumerator ObstacleSeparation()
    {
        ClearAgents();
        yield return null;
        Level(12f);
        ProbeLog.Value("release", Application.unityVersion);
        foreach (var (name, neighbour, startX, bottomAtFloor, noAvoidance) in
            new (string, SeparationNeighbour, float, bool, bool)[]
            {
                ("clear", SeparationNeighbour.Empty, -1.08f, false, false),
                ("post", SeparationNeighbour.Capsule, -1.08f, false, false),
                ("farther", SeparationNeighbour.Capsule, -1.40f, false, false),
                ("neighbour", SeparationNeighbour.Agent, -1.08f, false, false),
                ("touch", SeparationNeighbour.Capsule, -0.72f, true, false),
                ("passthrough", SeparationNeighbour.Capsule, -0.72f, true, true),
            })
        {
            var at = new Vector3(0.07f, 1f / 15f, -0.12f);
            GameObject obstruction = null;
            if (neighbour != SeparationNeighbour.Empty)
            {
                obstruction = new GameObject(name);
                obstruction.transform.position = bottomAtFloor ? at + Vector3.up : at;
                if (neighbour == SeparationNeighbour.Agent)
                {
                    var standing = obstruction.AddComponent<NavMeshAgent>();
                    standing.avoidancePriority = 20;
                    standing.obstacleAvoidanceType = ObstacleAvoidanceType.NoObstacleAvoidance;
                }
                else
                {
                    var obstacle = obstruction.AddComponent<NavMeshObstacle>();
                    obstacle.shape = NavMeshObstacleShape.Capsule;
                    obstacle.radius = 0.5f;
                    obstacle.height = 2f;
                    obstacle.carving = false;
                }
            }
            yield return null;
            var mover = new GameObject("mover");
            mover.transform.position = new Vector3(startX + at.x, at.y, at.z + 0.37f);
            var agent = mover.AddComponent<NavMeshAgent>();
            if (noAvoidance) agent.obstacleAvoidanceType = ObstacleAvoidanceType.NoObstacleAvoidance;
            agent.SetDestination(new Vector3(6f, at.y, at.z + 0.37f));
            for (int frame = 1; frame <= 30; frame++)
            {
                yield return null;
                if (frame > 5 && frame % 10 != 0) continue;
                string key = name + ".f" + frame;
                ProbeLog.Value(key + ".at", agent.nextPosition);
                ProbeLog.Value(key + ".desired", agent.desiredVelocity);
                ProbeLog.Value(key + ".velocity", agent.velocity);
                ProbeLog.Value(key + ".pathPending", agent.pathPending);
                ProbeLog.Value(key + ".pathStatus", agent.pathStatus.ToString());
            }
            Destroy(mover);
            if (obstruction != null) Destroy(obstruction);
            yield return null;
        }

        foreach (var (name, centerHeight, capsuleHeight, speed, axisOffset, route) in
            new (string, float, float, float, float?, CapsuleRoute)[]
        {
            ("shaft", 0f, 2f, 3.5f, null, CapsuleRoute.None),
            ("lower-cap", -0.75f, 2f, 3.5f, null, CapsuleRoute.None),
            ("upper-cap", 2.75f, 2f, 3.5f, null, CapsuleRoute.None),
            ("above", 3.05f, 2f, 3.5f, null, CapsuleRoute.None),
            ("tall", 0f, 20f, 3.5f, null, CapsuleRoute.None),
            ("zero-speed", 0f, 2f, 0f, null, CapsuleRoute.None),
            ("slow-speed", 0f, 2f, 0.01f, null, CapsuleRoute.None),
            ("zero-foot", 1f, 2f, 0f, null, CapsuleRoute.None),
            ("short", 0f, 0.4f, 3.5f, null, CapsuleRoute.None),
            ("on-axis", 0f, 2f, 3.5f, 0f, CapsuleRoute.None),
            ("on-axis-path", 0f, 2f, 3.5f, 0f, CapsuleRoute.AlongZ),
            ("lower-cap-path", -0.75f, 2f, 3.5f, null, CapsuleRoute.AlongZ),
            ("above-path", 3.05f, 2f, 3.5f, null, CapsuleRoute.AlongZ),
            ("cap-graze", -0.75f, 2f, 3.5f, null, CapsuleRoute.GrazeCap),
            ("near-axis-left", 0f, 2f, 3.5f, -0.00005f, CapsuleRoute.None),
            ("near-axis-right", 0f, 2f, 3.5f, 0.00005f, CapsuleRoute.None),
        })
        {
            float floor = 1f / 15f;
            var post = new GameObject("post");
            var center = new Vector3(0.07f, floor + centerHeight, -0.12f);
            post.transform.position = center;
            var obstacle = post.AddComponent<NavMeshObstacle>();
            obstacle.shape = NavMeshObstacleShape.Capsule;
            obstacle.radius = 0.5f;
            obstacle.height = capsuleHeight;
            yield return null;

            var mover = new GameObject("mover");
            var start = new Vector3(-0.68f, floor, 0.08f);
            if (axisOffset.HasValue)
                start = new Vector3(center.x + axisOffset.Value, floor, center.z);
            if (route == CapsuleRoute.GrazeCap) start = new Vector3(-1.51f, floor, 0.85f);
            mover.transform.position = start;
            var agent = mover.AddComponent<NavMeshAgent>();
            agent.height = 2f;
            agent.speed = speed;
            if (route == CapsuleRoute.AlongZ) agent.SetDestination(new Vector3(start.x, floor, -7f));
            if (route == CapsuleRoute.GrazeCap) agent.SetDestination(new Vector3(6f, floor, start.z));
            yield return null;
            ProbeLog.Value(name + ".f1.at", agent.nextPosition);
            if (route != CapsuleRoute.None) ProbeLog.Value(name + ".f1.desired", agent.desiredVelocity);
            yield return Frames(2);
            ProbeLog.Value(name + ".f3.at", agent.nextPosition);
            if (route != CapsuleRoute.None) ProbeLog.Value(name + ".f3.desired", agent.desiredVelocity);
            Destroy(mover);
            Destroy(post);
            yield return null;
        }

        yield return ClippedCapContacts();
    }

    /// <summary>Non-carving obstacles of other shapes than an upright capsule: boxes (square,
    /// long, turned about the vertical, scaled, tilted) and capsules lying or tilted. Contact: an
    /// agent placed inside or near the obstacle, its positions in the first three frames. Steering:
    /// an agent walking past the obstacle, its position and velocity every fifth frame.</summary>
    IEnumerator ObstacleShapes()
    {
        ClearAgents();
        yield return null;
        Level(12f);
        ProbeLog.Value("release", Application.unityVersion);
        float floor = 1f / 15f;
        var center = new Vector3(0.11f, floor + 1f, 0.07f);
        var shapes = new (string name, NavMeshObstacleShape shape, Vector3 size, Vector3 euler, Vector3 scale, float lift)[]
        {
            ("box", NavMeshObstacleShape.Box, new Vector3(1f, 2f, 1f), Vector3.zero, Vector3.one, 0f),
            ("boxlong", NavMeshObstacleShape.Box, new Vector3(3f, 2f, 1f), Vector3.zero, Vector3.one, 0f),
            ("boxturn", NavMeshObstacleShape.Box, new Vector3(3f, 2f, 1f), new Vector3(0f, 30f, 0f), Vector3.one, 0f),
            ("boxscaled", NavMeshObstacleShape.Box, new Vector3(1f, 2f, 1f), Vector3.zero, new Vector3(2f, 1f, 0.5f), 0f),
            ("boxtilt", NavMeshObstacleShape.Box, new Vector3(3f, 2f, 1f), new Vector3(0f, 0f, 30f), Vector3.one, 0f),
            ("caplying", NavMeshObstacleShape.Capsule, new Vector3(0.5f, 3f, 0f), new Vector3(0f, 0f, 90f), Vector3.one, 0f),
            ("captilt", NavMeshObstacleShape.Capsule, new Vector3(0.5f, 3f, 0f), new Vector3(0f, 0f, 45f), Vector3.one, 0f),
            ("captiltx", NavMeshObstacleShape.Capsule, new Vector3(0.5f, 3f, 0f), new Vector3(45f, 0f, 0f), Vector3.one, 0f),
            ("boxbig", NavMeshObstacleShape.Box, new Vector3(4f, 2f, 4f), Vector3.zero, Vector3.one, 0f),
            ("boxtilt1", NavMeshObstacleShape.Box, new Vector3(3f, 2f, 1f), new Vector3(0f, 0f, 1f), Vector3.one, 0f),
            ("boxtilt10", NavMeshObstacleShape.Box, new Vector3(3f, 2f, 1f), new Vector3(0f, 0f, 10f), Vector3.one, 0f),
            ("boxtiltx", NavMeshObstacleShape.Box, new Vector3(3f, 2f, 1f), new Vector3(30f, 0f, 0f), Vector3.one, 0f),
            // The same 1 x 2 x 1 box sunk 0.1 m and 1 m and raised 0.5 m; a box lying as an FBX root
            // turns it (-90 degrees about x, its 2 m side vertical), level and sunk; a 0.01 degree tilt.
            ("boxsunk", NavMeshObstacleShape.Box, new Vector3(1f, 2f, 1f), Vector3.zero, Vector3.one, -0.1f),
            ("boxfloor", NavMeshObstacleShape.Box, new Vector3(1f, 2f, 1f), Vector3.zero, Vector3.one, -1f),
            ("boxraised", NavMeshObstacleShape.Box, new Vector3(1f, 2f, 1f), Vector3.zero, Vector3.one, 0.5f),
            ("boxfbx", NavMeshObstacleShape.Box, new Vector3(1f, 1f, 2f), new Vector3(-90f, 0f, 0f), Vector3.one, 0f),
            ("boxfbxsunk", NavMeshObstacleShape.Box, new Vector3(1f, 1f, 2f), new Vector3(-90f, 0f, 0f), Vector3.one, -0.1f),
            ("boxtilt001", NavMeshObstacleShape.Box, new Vector3(3f, 2f, 1f), new Vector3(0f, 0f, 0.01f), Vector3.one, 0f),
            // Boxes against the agent's height span (its feet at the floor, its head 2 m up):
            // inside it (also turned, turned as an FBX root, tilted), over its head, over its feet,
            // over both, above it.
            ("boxinside", NavMeshObstacleShape.Box, new Vector3(1f, 1f, 1f), Vector3.zero, Vector3.one, 0f),
            ("boxinsideturn", NavMeshObstacleShape.Box, new Vector3(1f, 1f, 1f), new Vector3(0f, 30f, 0f), Vector3.one, 0f),
            ("boxinsidefbx", NavMeshObstacleShape.Box, new Vector3(1f, 1f, 1f), new Vector3(-90f, 0f, 0f), Vector3.one, 0f),
            ("boxinsidetilt", NavMeshObstacleShape.Box, new Vector3(1f, 1f, 1f), new Vector3(0f, 0f, 30f), Vector3.one, 0f),
            ("boxhead", NavMeshObstacleShape.Box, new Vector3(1f, 1.5f, 1f), Vector3.zero, Vector3.one, 1.25f),
            ("boxfeet", NavMeshObstacleShape.Box, new Vector3(1f, 1f, 1f), Vector3.zero, Vector3.one, -1f),
            ("boxtall", NavMeshObstacleShape.Box, new Vector3(1f, 4f, 1f), Vector3.zero, Vector3.one, 0f),
            ("boxabove", NavMeshObstacleShape.Box, new Vector3(1f, 1f, 1f), Vector3.zero, Vector3.one, 2f),
        };
        var starts = new[]
        {
            new Vector2(0f, 0f), new Vector2(-0.25f, 0.1f), new Vector2(0.6f, -0.2f),
            new Vector2(1.2f, 0.45f), new Vector2(1.7f, 0.8f), new Vector2(0.3f, 0.95f),
        };
        GameObject Place((string name, NavMeshObstacleShape shape, Vector3 size, Vector3 euler, Vector3 scale, float lift) s)
        {
            var post = new GameObject(s.name);
            post.transform.position = center + new Vector3(0f, s.lift, 0f);
            post.transform.rotation = Quaternion.Euler(s.euler);
            post.transform.localScale = s.scale;
            var obstacle = post.AddComponent<NavMeshObstacle>();
            obstacle.carving = false;
            obstacle.shape = s.shape;
            if (s.shape == NavMeshObstacleShape.Box) obstacle.size = s.size;
            else { obstacle.radius = s.size.x; obstacle.height = s.size.y; }
            return post;
        }
        foreach (var s in shapes)
        {
            for (int i = 0; i < starts.Length; i++)
            {
                var post = Place(s);
                yield return null;
                var mover = new GameObject("mover");
                mover.transform.position = new Vector3(center.x + starts[i].x, floor, center.z + starts[i].y);
                var agent = mover.AddComponent<NavMeshAgent>();
                string key = "contact." + s.name + ".s" + i;
                for (int frame = 1; frame <= 3; frame++)
                {
                    yield return null;
                    ProbeLog.Value(key + ".f" + frame + ".at", agent.nextPosition);
                }
                Destroy(mover);
                Destroy(post);
                yield return null;
            }
        }
        foreach (var s in shapes)
        {
            if (s.name == "boxscaled" || s.name == "captiltx") continue;
            foreach (float lane in new[] { 0.3f, 0.9f })
            {
                var post = Place(s);
                yield return null;
                var mover = new GameObject("mover");
                mover.transform.position = new Vector3(center.x - 4f, floor, center.z + lane);
                var agent = mover.AddComponent<NavMeshAgent>();
                agent.SetDestination(new Vector3(center.x + 6f, floor, center.z + lane));
                string key = "steer." + s.name + ".z" + lane.ToString("0.0", System.Globalization.CultureInfo.InvariantCulture);
                for (int frame = 1; frame <= 80; frame++)
                {
                    yield return null;
                    if (frame % 5 != 0) continue;
                    ProbeLog.Value(key + ".f" + frame + ".at", agent.nextPosition);
                    ProbeLog.Value(key + ".f" + frame + ".velocity", agent.velocity);
                }
                Destroy(mover);
                Destroy(post);
                yield return null;
            }
        }
        // A box (1 x 2 x 1) crossing the agent's lane at 1 m/s, moved by its transform each frame;
        // then the same box carving only while it stands still.
        foreach (var (key, carving, lift) in new[] { ("steer.boxmoving", false, 0f), ("steer.boxcarvemoving", true, 0f),
                     ("steer.boxmovingsunk", false, -0.1f), ("steer.boxcarvemovingsunk", true, -0.1f) })
        {
            var post = Place(shapes[0]);
            if (carving)
            {
                var carver = post.GetComponent<NavMeshObstacle>();
                carver.carving = true;
                carver.carveOnlyStationary = true;
            }
            post.transform.position = center + new Vector3(0f, lift, 2f);
            yield return null;
            var mover = new GameObject("mover");
            mover.transform.position = new Vector3(center.x - 4f, floor, center.z);
            var agent = mover.AddComponent<NavMeshAgent>();
            agent.SetDestination(new Vector3(center.x + 6f, floor, center.z));
            for (int frame = 1; frame <= 80; frame++)
            {
                post.transform.position += new Vector3(0f, 0f, -1f) * Time.deltaTime;
                yield return null;
                if (frame % 5 != 0) continue;
                ProbeLog.Value(key + ".f" + frame + ".at", agent.nextPosition);
                ProbeLog.Value(key + ".f" + frame + ".velocity", agent.velocity);
            }
            Destroy(mover);
            Destroy(post);
            yield return null;
        }
        // Capsules whose shaft reaches above or below the agent's height, or lies wholly beyond it:
        // continuity across the height boundary (45 deg h3.82 vs h3.84), steep poles clipped at both
        // ends (30 deg h6, 60 deg h8, 5 deg h6), one-sided clips (sunk, raised, 135 deg), non-uniform
        // scale, and caps reaching across the feet or head at 5, 10 and 90 degrees.
        var clippedCapsules = new (string name, float radius, float height, Vector3 euler, Vector3 scale, float lift, Vector2[] points)[]
        {
            ("cap45h382", 0.5f, 3.82f, new Vector3(0f, 0f, 45f), Vector3.one, 0f,
                new[] { new Vector2(0f, 0f), new Vector2(0.9f, 0f), new Vector2(1.5f, 0f), new Vector2(-1.5f, 0.2f), new Vector2(2.1f, 0f) }),
            ("cap45h384", 0.5f, 3.84f, new Vector3(0f, 0f, 45f), Vector3.one, 0f,
                new[] { new Vector2(0f, 0f), new Vector2(0.9f, 0f), new Vector2(1.5f, 0f), new Vector2(-1.5f, 0.2f), new Vector2(2.1f, 0f) }),
            ("cap30h6", 0.5f, 6f, new Vector3(0f, 0f, 30f), Vector3.one, 0f,
                new[] { new Vector2(0f, 0f), new Vector2(-0.9f, 0f), new Vector2(-1.05f, 0f), new Vector2(-1.3f, 0f), new Vector2(-1.6f, 0f), new Vector2(-1.7f, 0f), new Vector2(1.3f, 0.2f) }),
            ("cap60h8", 0.5f, 8f, new Vector3(0f, 0f, 60f), Vector3.one, 0f,
                new[] { new Vector2(0f, 0f), new Vector2(-2.2f, 0.1f), new Vector2(-3.0f, 0f), new Vector2(-3.3f, 0f), new Vector2(2.8f, 0.2f) }),
            ("cap5h6", 0.5f, 6f, new Vector3(0f, 0f, 5f), Vector3.one, 0f,
                new[] { new Vector2(0f, 0f), new Vector2(-0.8f, 0f), new Vector2(-1.05f, 0f), new Vector2(-1.15f, 0f) }),
            ("cap45sunk", 0.5f, 4f, new Vector3(0f, 0f, 45f), Vector3.one, -1f,
                new[] { new Vector2(0f, 0f), new Vector2(-0.9f, 0.1f), new Vector2(-1.5f, 0f), new Vector2(0.8f, 0f), new Vector2(1.5f, 0f) }),
            ("cap45raised", 0.5f, 4f, new Vector3(0f, 0f, 45f), Vector3.one, 1f,
                new[] { new Vector2(0f, 0f), new Vector2(-0.9f, 0.1f), new Vector2(-1.5f, 0f), new Vector2(0.8f, 0f), new Vector2(1.5f, 0f) }),
            ("cap135sunk", 0.5f, 4f, new Vector3(0f, 0f, 135f), Vector3.one, -1f,
                new[] { new Vector2(0f, 0f), new Vector2(-0.9f, 0.1f), new Vector2(0.8f, 0f), new Vector2(1.5f, 0f) }),
            ("cap45scaled", 0.5f, 4.5f, new Vector3(0f, 0f, 45f), new Vector3(1.4f, 1.2f, 0.8f), 0f,
                new[] { new Vector2(0f, 0f), new Vector2(1.2f, 0.2f), new Vector2(-1.6f, 0f), new Vector2(-2.2f, 0f), new Vector2(-2.6f, 0f) }),
            ("cap5low", 0.5f, 3f, new Vector3(0f, 0f, 5f), Vector3.one, -2.25f,
                new[] { new Vector2(0f, 0f), new Vector2(-0.2f, 0.1f), new Vector2(-0.6f, 0.1f), new Vector2(0.5f, 0f) }),
            ("cap5high", 0.5f, 3f, new Vector3(0f, 0f, 5f), Vector3.one, 2.25f,
                new[] { new Vector2(0f, 0f), new Vector2(0.2f, 0.1f), new Vector2(0.6f, 0.1f), new Vector2(-0.5f, 0f) }),
            ("cap10low", 0.5f, 3f, new Vector3(0f, 0f, 10f), Vector3.one, -2.25f,
                new[] { new Vector2(0f, 0f), new Vector2(-0.3f, 0.1f), new Vector2(-0.8f, 0.1f), new Vector2(0.5f, 0f) }),
            ("cap10high", 0.5f, 3f, new Vector3(0f, 0f, 10f), Vector3.one, 2.25f,
                new[] { new Vector2(0f, 0f), new Vector2(-0.2f, 0.1f), new Vector2(0.3f, 0.1f), new Vector2(0.8f, 0.1f), new Vector2(-0.5f, 0f) }),
            ("caplyinglow", 0.5f, 3f, new Vector3(0f, 0f, 90f), Vector3.one, -1.25f,
                new[] { new Vector2(0f, 0f), new Vector2(0.6f, -0.2f), new Vector2(1.2f, 0.45f), new Vector2(0.3f, 0.85f) }),
            ("caplyinghigh", 0.5f, 3f, new Vector3(0f, 0f, 90f), Vector3.one, 1.25f,
                new[] { new Vector2(0f, 0f), new Vector2(0.6f, -0.2f), new Vector2(1.2f, 0.45f), new Vector2(0.3f, 0.85f) }),
            ("caplyingabove", 0.5f, 3f, new Vector3(0f, 0f, 90f), Vector3.one, 1.6f,
                new[] { new Vector2(0f, 0f), new Vector2(0.6f, -0.2f) }),
            ("cap45shortlow", 0.5f, 1.6f, new Vector3(0f, 0f, 45f), Vector3.one, -1.25f,
                new[] { new Vector2(0.8f, 0f), new Vector2(0.2f, 0.2f), new Vector2(-0.5f, 0f), new Vector2(0f, 0.3f) }),
            ("cap45shortlow2", 0.5f, 1.6f, new Vector3(0f, 0f, 45f), Vector3.one, -1.29f,
                new[] { new Vector2(0.8f, 0f), new Vector2(0.2f, 0.2f), new Vector2(-0.5f, 0f) }),
            ("cap45shorthigh", 0.5f, 1.6f, new Vector3(0f, 0f, 45f), Vector3.one, 1.25f,
                new[] { new Vector2(-0.8f, 0f), new Vector2(-0.2f, 0.2f), new Vector2(0.5f, 0f) }),
            ("cap45low", 0.5f, 3f, new Vector3(0f, 0f, 45f), Vector3.one, -1.75f,
                new[] { new Vector2(0.3f, 0f), new Vector2(-0.2f, 0.2f), new Vector2(-1f, 0f) }),
            ("cap8low", 0.5f, 3f, new Vector3(0f, 0f, 8f), Vector3.one, -2.25f,
                new[] { new Vector2(0f, 0f), new Vector2(-0.3f, 0.1f), new Vector2(0.5f, 0f) }),
            ("cap85low", 0.5f, 3f, new Vector3(0f, 0f, 8.5f), Vector3.one, -2.25f,
                new[] { new Vector2(0f, 0f), new Vector2(-0.3f, 0.1f), new Vector2(0.5f, 0f) }),
            ("capspheretilt", 0.5f, 0.5f, new Vector3(0f, 0f, 45f), Vector3.one, -1.25f,
                new[] { new Vector2(0.1f, 0f), new Vector2(-0.2f, 0.1f), new Vector2(0.6f, 0f) }),
        };
        foreach (var c in clippedCapsules)
        {
            for (int i = 0; i < c.points.Length; i++)
            {
                var post = new GameObject(c.name);
                post.transform.position = center + new Vector3(0f, c.lift, 0f);
                post.transform.rotation = Quaternion.Euler(c.euler);
                post.transform.localScale = c.scale;
                var obstacle = post.AddComponent<NavMeshObstacle>();
                obstacle.carving = false;
                obstacle.shape = NavMeshObstacleShape.Capsule;
                obstacle.radius = c.radius;
                obstacle.height = c.height;
                yield return null;
                var mover = new GameObject("mover");
                mover.transform.position = new Vector3(center.x + c.points[i].x, floor, center.z + c.points[i].y);
                var agent = mover.AddComponent<NavMeshAgent>();
                string key = "contact." + c.name + ".s" + i;
                for (int frame = 1; frame <= 3; frame++)
                {
                    yield return null;
                    ProbeLog.Value(key + ".f" + frame + ".at", agent.nextPosition);
                }
                Destroy(mover);
                Destroy(post);
                yield return null;
            }
        }
        // Neighbour ranking control: 8 closer upright capsules around the agent (radius 0.2, 1.6 m away)
        // plus one lying capsule centered 2.5 m away whose shaft reaches the agent's start.
        {
            var decoys = new List<GameObject>();
            for (int i = 0; i < 8; i++)
            {
                float a = i * Mathf.PI * 0.25f;
                var d = new GameObject("decoy" + i);
                d.transform.position = new Vector3(center.x - 0.3f + Mathf.Cos(a) * 1.6f, floor + 1f, center.z + Mathf.Sin(a) * 1.6f);
                var ob = d.AddComponent<NavMeshObstacle>();
                ob.carving = false;
                ob.shape = NavMeshObstacleShape.Capsule;
                ob.radius = 0.2f;
                ob.height = 2f;
                decoys.Add(d);
            }
            var bar = new GameObject("caprank");
            bar.transform.position = center + new Vector3(2.5f, 0f, 0f);
            bar.transform.rotation = Quaternion.Euler(0f, 0f, 90f);
            var barOb = bar.AddComponent<NavMeshObstacle>();
            barOb.carving = false;
            barOb.shape = NavMeshObstacleShape.Capsule;
            barOb.radius = 0.5f;
            barOb.height = 6f;
            yield return null;
            var mover = new GameObject("mover");
            mover.transform.position = new Vector3(center.x - 0.3f, floor, center.z);
            var agent = mover.AddComponent<NavMeshAgent>();
            for (int frame = 1; frame <= 3; frame++)
            {
                yield return null;
                ProbeLog.Value("contact.caprank.s0.f" + frame + ".at", agent.nextPosition);
            }
            Destroy(mover);
            Destroy(bar);
            foreach (var d in decoys) Destroy(d);
            yield return null;
        }
        // Yawed lying capsule admission boundary with zero-speed agent: 45-degree yawed bar
        // (radius 0.5, height 6) at horizontal distance 3.45 m along its shaft, at three heights
        // (ry = 1.0, 1.6, 1.42) separating true reach (3.0 m), horizontal half-diagonal (3.207 m),
        // and 3D half-diagonal (3.246 m).
        {
            float[] lifts = { 0f, 0.6f, 0.42f };
            for (int i = 0; i < lifts.Length; i++)
            {
                var bar = new GameObject("caprankyaw");
                bar.transform.position = center + new Vector3(2.4395f, lifts[i], -2.4395f);
                bar.transform.rotation = Quaternion.Euler(0f, 45f, 90f);
                var barOb = bar.AddComponent<NavMeshObstacle>();
                barOb.carving = false;
                barOb.shape = NavMeshObstacleShape.Capsule;
                barOb.radius = 0.5f;
                barOb.height = 6f;
                yield return null;
                var mover = new GameObject("mover");
                mover.transform.position = new Vector3(center.x, floor, center.z);
                var agent = mover.AddComponent<NavMeshAgent>();
                agent.speed = 0f;
                string key = "contact.caprankyaw.s" + i;
                for (int frame = 1; frame <= 3; frame++)
                {
                    yield return null;
                    ProbeLog.Value(key + ".f" + frame + ".at", agent.nextPosition);
                }
                Destroy(mover);
                Destroy(bar);
                yield return null;
            }
        }
        // Overhead lying capsule competing with 7 decoys and 1 overlapping ground obstacle for the
        // 8-neighbour cap.
        {
            var decoys = new List<GameObject>();
            for (int i = 0; i < 7; i++)
            {
                float a = (i + 1) * Mathf.PI * 0.25f;
                var d = new GameObject("decoy" + i);
                d.transform.position = new Vector3(center.x + Mathf.Cos(a) * 0.85f, floor, center.z + Mathf.Sin(a) * 0.85f);
                var ob = d.AddComponent<NavMeshObstacle>();
                ob.carving = false;
                ob.shape = NavMeshObstacleShape.Capsule;
                ob.radius = 0.2f;
                ob.height = 2f;
                decoys.Add(d);
            }
            var ground = new GameObject("ground");
            ground.transform.position = center + new Vector3(0.85f, 0f, 0f);
            var groundOb = ground.AddComponent<NavMeshObstacle>();
            groundOb.carving = false;
            groundOb.shape = NavMeshObstacleShape.Capsule;
            groundOb.radius = 0.5f;
            groundOb.height = 2f;
            var overhead = new GameObject("overhead");
            overhead.transform.position = new Vector3(center.x, floor + 5f, center.z);
            overhead.transform.rotation = Quaternion.Euler(0f, 0f, 90f);
            var overOb = overhead.AddComponent<NavMeshObstacle>();
            overOb.carving = false;
            overOb.shape = NavMeshObstacleShape.Capsule;
            overOb.radius = 0.5f;
            overOb.height = 12f;
            yield return null;
            var mover = new GameObject("mover");
            mover.transform.position = new Vector3(center.x, floor, center.z);
            var agent = mover.AddComponent<NavMeshAgent>();
            for (int frame = 1; frame <= 3; frame++)
            {
                yield return null;
                ProbeLog.Value("contact.caprankoverhead.s0.f" + frame + ".at", agent.nextPosition);
            }
            Destroy(mover);
            Destroy(overhead);
            Destroy(ground);
            foreach (var d in decoys) Destroy(d);
            yield return null;
        }
    }

    IEnumerator ClippedCapContacts()
    {
        float floor = 1f / 15f;
        foreach (var (name, centerHeight, scale, startX, startZ) in
            new (string, float, Vector3, float, float)[]
        {
            ("scaled-cap-interior", -0.65f, new Vector3(1.4f, 1.2f, 0.8f), -0.45f, 0f),
            ("cap-interior", -0.75f, Vector3.one, -0.09f, 0.07f),
            ("cap-surface-near", -0.75f, Vector3.one, 0.11f - 0.4330627f, 0.07f),
            ("cap-surface-far", -0.75f, Vector3.one, 0.11f - 0.4331627f, 0.07f),
            ("lower-seam", -0.5f, Vector3.one, -0.09f, 0.07f),
            ("lower-shaft-side", -0.49999994f, Vector3.one, -0.09f, 0.07f),
            ("lower-cap-side", -0.50000006f, Vector3.one, -0.09f, 0.07f),
            ("upper-seam", 2.5f, Vector3.one, -0.09f, 0.07f),
            ("upper-shaft-side", 2.4999998f, Vector3.one, -0.09f, 0.07f),
            ("upper-cap-side", 2.5000002f, Vector3.one, -0.09f, 0.07f),
            ("lower-apex", -1f, Vector3.one, 0.11f, 0.07f),
            ("past-lower-apex", -1.0000001f, Vector3.one, 0.11f, 0.07f),
        })
        {
            var post = new GameObject("post");
            post.transform.position = new Vector3(0.11f, floor + centerHeight, 0.07f);
            post.transform.localScale = scale;
            var obstacle = post.AddComponent<NavMeshObstacle>();
            obstacle.shape = NavMeshObstacleShape.Capsule;
            obstacle.radius = 0.5f;
            obstacle.height = 2f;
            yield return null;

            var mover = new GameObject("mover");
            mover.transform.position = new Vector3(startX, floor, startZ);
            var agent = mover.AddComponent<NavMeshAgent>();
            for (int frame = 1; frame <= 3; frame++)
            {
                yield return null;
                ProbeLog.Value(name + ".f" + frame + ".at", agent.nextPosition);
            }
            Destroy(mover);
            Destroy(post);
            yield return null;
        }
    }

    /// <summary>Agents without avoidance and NavMesh obstacles (not carving, capsules of radius
    /// 0.5): `through` (no avoidance) and `avoider` (default avoidance) walk at a post on their line;
    /// `standing` (default avoidance, no destination) and `plain` (no avoidance) start 0.3 m
    /// apart.</summary>
    IEnumerator ReplanNone()
    {
        ClearAgents();
        yield return null;
        Level(8f);
        var posts = new List<GameObject>();
        foreach (float z in new[] { -4f, 0f })
        {
            var post = new GameObject("post");
            post.transform.position = new Vector3(0.02f, 0f, z + 0.03f);
            var obstacle = post.AddComponent<NavMeshObstacle>();
            obstacle.shape = NavMeshObstacleShape.Capsule;
            obstacle.radius = 0.5f;
            obstacle.height = 2f;
            obstacle.carving = false;
            posts.Add(post);
        }
        NavMeshAgent Make(string name, Vector3 at, Vector3? to, bool avoid)
        {
            var go = new GameObject(name);
            go.transform.position = at;
            var agent = go.AddComponent<NavMeshAgent>();
            if (!avoid) agent.obstacleAvoidanceType = ObstacleAvoidanceType.NoObstacleAvoidance;
            if (to.HasValue) agent.SetDestination(to.Value);
            return agent;
        }
        var through = Make("through", new Vector3(-6f, 0f, -4f), new Vector3(6f, 0f, -4f), false);
        var avoider = Make("avoider", new Vector3(-6f, 0f, 0f), new Vector3(6f, 0f, 0f), true);
        var standing = Make("standing", new Vector3(-3f, 0f, 4f), null, true);
        var plain = Make("plain", new Vector3(-2.7f, 0f, 4f), null, false);
        yield return Follow(new[] { through, avoider, standing, plain }, 10, 150);
        foreach (var post in posts) Destroy(post);
        yield return null;
    }

    /// <summary>One floor built as two NavMeshes whose bounds meet at x = 0 (a tile edge), so each
    /// is cut there: whether paths, rays and agents cross from one to the other.</summary>
    IEnumerator PlaceAdjacent()
    {
        ClearAgents();
        yield return null;
        var settings = NavMesh.GetSettingsByID(0);
        settings.overrideTileSize = true;
        settings.tileSize = 32;
        var floor = new List<NavMeshBuildSource> { Source(new Vector3(Off.x, -0.05f, Off.y), new Vector3(20f, 0.1f, 12f), 0, 0f) };
        NavMesh.AddNavMeshData(NavMeshBuilder.BuildNavMeshData(settings, floor, new Bounds(new Vector3(-5.333f, 0f, 0f), new Vector3(10.667f, 10f, 16f)), Vector3.zero, Quaternion.identity));
        NavMesh.AddNavMeshData(NavMeshBuilder.BuildNavMeshData(settings, floor, new Bounds(new Vector3(5.333f, 0f, 0f), new Vector3(10.667f, 10f, 16f)), Vector3.zero, Quaternion.identity));
        yield return Frames(2);
        LogMesh();
        Path("p", new Vector3(-6f, 0f, -1f), new Vector3(6f, 0f, 2f));
        bool blocked = NavMesh.Raycast(new Vector3(-6f, 0f, 1f), new Vector3(6f, 0f, 1f), out var rh, NavMesh.AllAreas);
        ProbeLog.Value("ray", blocked + " " + P(rh.position));
        foreach (float x in new[] { -0.3f, -0.05f, 0.05f, 0.3f })
            ProbeLog.Value("s" + Name(x), NavMesh.SamplePosition(new Vector3(x, 0.3f, 0.5f), out var hit, 1f, NavMesh.AllAreas) ? P(hit.position) : "none");
        var go = new GameObject("walker");
        go.transform.position = new Vector3(-6f, 0f, 0f);
        var agent = go.AddComponent<NavMeshAgent>();
        agent.SetDestination(new Vector3(6f, 0f, 0f));
        yield return Frames(200);
        ProbeLog.Value("walk.at", agent.nextPosition);
        ProbeLog.Value("walk.status", agent.pathStatus.ToString());
        Destroy(go);
    }

    /// <summary>Links between two copies of a NavMesh of 5.33 m tiles: one where it was built, one
    /// moved (`m`), or moved and turned 30 degrees (`r30`), 5 m away. A 9 m link and a 2 m wide link
    /// from the first to the second (their ends lie on the second's tiles, their starts and ends
    /// further apart than a tile): paths both ways, SamplePosition at the end, and an agent
    /// crossing.</summary>
    IEnumerator PlaceLinks()
    {
        ClearAgents();
        yield return null;
        var settings = NavMesh.GetSettingsByID(0);
        settings.overrideTileSize = true;
        settings.tileSize = 32;
        var sources = new List<NavMeshBuildSource> { Source(new Vector3(Off.x, -0.05f, Off.y), new Vector3(16f, 0.1f, 16f), 0, 0f) };
        var data = NavMeshBuilder.BuildNavMeshData(settings, sources, new Bounds(Vector3.zero, new Vector3(20f, 10f, 20f)), Vector3.zero, Quaternion.identity);
        foreach (var (name, pos, rot) in new[]
        {
            ("m", new Vector3(30f, 0f, 2f), Quaternion.identity),
            ("r30", new Vector3(24f, 0f, 6f), Quaternion.Euler(0f, 30f, 0f)),
        })
        {
            Vector3 B(float x, float z) => pos + rot * new Vector3(x, 0f, z);
            var first = NavMesh.AddNavMeshData(data);
            var second = NavMesh.AddNavMeshData(data, pos, rot);
            var point = Link(new Vector3(7.3f, 0f, 2f), B(-7.3f, -1.5f));
            var wide = Link(new Vector3(7.3f, 0f, -5f), B(-7.3f, -6f), 0, 2f);
            yield return Frames(2);
            ProbeLog.Value(name + ".end.point", NavMesh.SamplePosition(B(-7.3f, -1.5f), out var hit, 1f, NavMesh.AllAreas) ? P(hit.position) : "none");
            Path(name + ".p.ab", new Vector3(-6f, 0f, 2f), B(5f, 1f));
            Path(name + ".p.ba", B(5f, 1f), new Vector3(-6f, 0f, 2f));
            Path(name + ".w.ab", new Vector3(-6f, 0f, -6f), B(5f, -6.5f));
            Path(name + ".w.ba", B(5f, -6.5f), new Vector3(-6f, 0f, -6.5f));
            var go = new GameObject("walker");
            go.transform.position = new Vector3(-6f, 0f, 2f);
            var agent = go.AddComponent<NavMeshAgent>();
            agent.SetDestination(B(5f, 1f));
            yield return Frames(2);
            ProbeLog.Value(name + ".walk.status", agent.pathStatus.ToString());
            ProbeLog.Value(name + ".walk.next.start", agent.nextOffMeshLinkData.startPos);
            ProbeLog.Value(name + ".walk.next.end", agent.nextOffMeshLinkData.endPos);
            for (int f = 0; f < 600 && agent.remainingDistance > 0.05f; f++) yield return null;
            ProbeLog.Value(name + ".walk.at", agent.nextPosition);
            Destroy(go);
            NavMesh.RemoveLink(point);
            NavMesh.RemoveLink(wide);
            NavMesh.RemoveNavMeshData(first);
            NavMesh.RemoveNavMeshData(second);
            yield return null;
        }
    }

    /// <summary>Reversed ground-to-ground portals seen from the funnel's apex: (1) a wide link
    /// onto a second floor whose corridor turns back across a narrow ground-to-ground portal
    /// strictly inside the open funnel cone (discriminating offset-only swap from no swap and
    /// full swap), plus an unreversed straight control and reverse crossings; (2) pure-ground
    /// U-turns round a thin central wall.</summary>
    IEnumerator FunnelReversed()
    {
        ClearAgents();
        NavMesh.RemoveAllNavMeshData();
        ResetCosts();
        NavMesh.SetAreaCost(Mud, 1f);
        yield return null;
        ProbeLog.Value("release", Application.unityVersion);

        var sourcesA = new List<NavMeshBuildSource>
        {
            Source(new Vector3(0.037f, -0.05f, -3.047f), new Vector3(12f, 0.1f, 6f), 0, 0f),
        };
        var sourcesB = new List<NavMeshBuildSource>
        {
            Source(new Vector3(0.037f, -0.05f, 4.953f), new Vector3(12f, 0.1f, 8f), 0, 0f),
            Source(new Vector3(0.037f, -0.05f, 3.053f), new Vector3(1.6f, 0.1f, 1.4f), Mud, 0f),
            Source(new Vector3(-3.337f, 0.5f, 3.253f), new Vector3(4.5f, 1f, 1.8f), Blocked, 0f),
            Source(new Vector3(3.337f, 0.5f, 3.253f), new Vector3(4.5f, 1f, 1.8f), Blocked, 0f),
        };
        var settings = NavMesh.GetSettingsByID(0);
        var dataA = NavMeshBuilder.BuildNavMeshData(settings, sourcesA, new Bounds(new Vector3(0f, 0f, -3f), new Vector3(16f, 6f, 10f)), Vector3.zero, Quaternion.identity);
        var dataB = NavMeshBuilder.BuildNavMeshData(settings, sourcesB, new Bounds(new Vector3(0f, 0f, 5f), new Vector3(16f, 6f, 12f)), Vector3.zero, Quaternion.identity);
        var instA = NavMesh.AddNavMeshData(dataA);
        var instB = NavMesh.AddNavMeshData(dataB);
        var link = Link(new Vector3(0f, 0f, -0.8f), new Vector3(0f, 0f, 5.2f), 0, 4f);
        LogMesh();
        yield return null;

        Path("wide.south_right", new Vector3(0f, 0f, -2.5f), new Vector3(2.5f, 0f, 1.5f));
        Path("wide.south_left", new Vector3(0f, 0f, -2.5f), new Vector3(-2.5f, 0f, 1.5f));
        Path("wide.mid_right", new Vector3(0f, 0f, -2.5f), new Vector3(0.5f, 0f, 1.5f));
        Path("wide.mid_left", new Vector3(0f, 0f, -2.5f), new Vector3(-0.5f, 0f, 1.5f));
        Path("wide.off_start", new Vector3(-1.5f, 0f, -2.5f), new Vector3(2.5f, 0f, 1.5f));
        Path("wide.straight_ctrl", new Vector3(0f, 0f, -2.5f), new Vector3(0.5f, 0f, 7.5f));
        Path("wide.back_right", new Vector3(2.5f, 0f, 1.5f), new Vector3(0f, 0f, -2.5f));
        Path("wide.back_left", new Vector3(-2.5f, 0f, 1.5f), new Vector3(0f, 0f, -2.5f));

        NavMesh.RemoveLink(link);
        NavMesh.RemoveNavMeshData(instB);
        NavMesh.RemoveNavMeshData(instA);
        yield return null;

        var uturn = Level(8f, new Part(0f, -1f, 0.5f, 8f, Blocked), new Part(0f, 4.5f, 4f, 1.5f, Mud));
        yield return null;

        Path("uturn.right", new Vector3(-2.5f, 0f, -4f), new Vector3(2.5f, 0f, -4f));
        Path("uturn.left", new Vector3(2.5f, 0f, -4f), new Vector3(-2.5f, 0f, -4f));
        Path("uturn.tight", new Vector3(-1.5f, 0f, -3f), new Vector3(1.5f, 0f, -3f));

        NavMesh.RemoveNavMeshData(uturn);
        ResetCosts();
        yield return null;
    }
}
