using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

public sealed class ArticulationNonConvexProbe : MonoBehaviour
{
    const float Dt = 0.02f;
    static string Output => Environment.GetEnvironmentVariable("ARTICULATION_NONCONVEX_OUT");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (!string.IsNullOrEmpty(Output))
            new GameObject(nameof(ArticulationNonConvexProbe)).AddComponent<ArticulationNonConvexProbe>();
    }

    static string F(float value) =>
        float.IsNaN(value) ? "\"NaN\"" :
        float.IsPositiveInfinity(value) ? "\"Infinity\"" :
        float.IsNegativeInfinity(value) ? "\"-Infinity\"" :
        value.ToString("R", CultureInfo.InvariantCulture);

    static string B(bool value) => value ? "true" : "false";
    static string Vec3(Vector3 v) => "[" + F(v.x) + "," + F(v.y) + "," + F(v.z) + "]";
    static string Text(string text) => "\"" + (text ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\r", "\\r").Replace("\n", "\\n") + "\"";
    static void Row(TextWriter file, string key, string value) =>
        file.WriteLine("{\"k\":\"" + key + "\",\"v\":" + value + "}");

    static void Step(int count = 1)
    {
        for (int i = 0; i < count; i++) Physics.Simulate(Dt);
    }

    sealed class LogCapture
    {
        internal readonly List<string> Messages = new List<string>();

        internal void Note(string message, string _, LogType type)
        {
            if (type == LogType.Error || type == LogType.Warning ||
                (type == LogType.Log && message.Contains("Can't add component")))
                Messages.Add($"{type}:{message}");
        }

        internal string Drain()
        {
            var joined = string.Join("\n", Messages);
            Messages.Clear();
            return joined;
        }
    }

    static Mesh MakeOffsetBoxMesh(string name, Vector3 offset)
    {
        var mesh = new Mesh { name = name };
        float x0 = offset.x - 0.5f, x1 = offset.x + 0.5f;
        float y0 = offset.y - 0.5f, y1 = offset.y + 0.5f;
        float z0 = offset.z - 0.5f, z1 = offset.z + 0.5f;
        mesh.vertices = new[]
        {
            new Vector3(x0, y0, z0), new Vector3(x1, y0, z0), new Vector3(x1, y1, z0), new Vector3(x0, y1, z0),
            new Vector3(x0, y0, z1), new Vector3(x1, y0, z1), new Vector3(x1, y1, z1), new Vector3(x0, y1, z1),
        };
        mesh.triangles = new[]
        {
            0,2,1, 0,3,2, 4,5,6, 4,6,7,
            0,1,5, 0,5,4, 2,3,7, 2,7,6,
            0,4,7, 0,7,3, 1,2,6, 1,6,5
        };
        mesh.RecalculateBounds();
        return mesh;
    }

    static Mesh MakeConcaveLMesh(string name)
    {
        var mesh = new Mesh { name = name };
        mesh.vertices = new[]
        {
            new Vector3(-1f, 0f, -1f), new Vector3(1f, 0f, -1f), new Vector3(1f, 0f, 1f), new Vector3(-1f, 0f, 1f),
            new Vector3(-1f, 0f, -1f), new Vector3(-1f, 2f, -1f), new Vector3(-1f, 2f, 1f), new Vector3(-1f, 0f, 1f),
        };
        mesh.triangles = new[]
        {
            0,2,1, 0,3,2,
            4,5,6, 4,6,7,
        };
        mesh.RecalculateBounds();
        return mesh;
    }

    static TerrainData MakeFlatTerrainData(bool withTree, out GameObject treePrefab)
    {
        treePrefab = null;
        var data = new TerrainData();
        data.heightmapResolution = 33;
        data.size = new Vector3(10f, 2f, 10f);
        var heights = new float[33, 33];
        for (int y = 0; y < 33; y++)
            for (int x = 0; x < 33; x++)
                heights[y, x] = 0.5f; // world y = +1.0 above terrain origin
        data.SetHeights(0, 0, heights);
        if (withTree)
        {
            treePrefab = GameObject.CreatePrimitive(PrimitiveType.Capsule);
            treePrefab.name = "TreeCapPrefab";
            treePrefab.SetActive(false);
            var cap = treePrefab.GetComponent<CapsuleCollider>();
            cap.center = new Vector3(0f, 1.5f, 0f);
            cap.radius = 0.5f;
            cap.height = 3f;
            data.treePrototypes = new[] { new TreePrototype { prefab = treePrefab } };
            data.treeInstances = new[]
            {
                new TreeInstance
                {
                    position = new Vector3(0.5f, 0.5f, 0.5f),
                    widthScale = 1f,
                    heightScale = 1f,
                    prototypeIndex = 0,
                }
            };
        }
        return data;
    }

    sealed class HitCounter : MonoBehaviour
    {
        public int Count;
        void OnCollisionEnter(Collision c) => Count++;
    }

    static bool DropSphereHits(Vector3 targetTop, float dropHeight = 1.2f, int steps = 40)
    {
        var ball = new GameObject("DropBall");
        ball.transform.position = targetTop + Vector3.up * dropHeight;
        var sc = ball.AddComponent<SphereCollider>();
        sc.radius = 0.25f;
        var rb = ball.AddComponent<Rigidbody>();
        rb.useGravity = true;
        rb.linearDamping = 0f;
        var counter = ball.AddComponent<HitCounter>();
        Physics.SyncTransforms();
        Step(steps);
        bool hit = counter.Count > 0 || ball.transform.position.y > targetTop.y - 0.1f;
        DestroyImmediate(ball);
        return hit;
    }

    void Start()
    {
        Directory.CreateDirectory(Output);
        Physics.simulationMode = SimulationMode.Script;
        Physics.gravity = new Vector3(0f, -9.81f, 0f);

        var log = new LogCapture();
        Application.logMessageReceived += log.Note;
        try
        {
            using (var file = File.CreateText(Path.Combine(Output, "values.jsonl")))
            {
                var boxMesh = MakeOffsetBoxMesh("OffsetBox", new Vector3(2f, 0f, 0f));
                var boxMesh2 = MakeOffsetBoxMesh("OffsetBox2", new Vector3(-2f, 0f, 0f));
                var lMesh = MakeConcaveLMesh("ConcaveL");

                // 1. Nonconvex MeshCollider on movable vs immovable root ArticulationBody
                for (int mode = 0; mode < 2; mode++)
                {
                    string tag = mode == 0 ? "root-mov" : "root-immov";
                    Vector3 pos = new Vector3(mode * 20f, 0f, 0f);
                    var go = new GameObject("MeshRoot_" + tag);
                    go.SetActive(false);
                    go.transform.position = pos;
                    var mc = go.AddComponent<MeshCollider>();
                    mc.sharedMesh = lMesh;
                    mc.convex = false;
                    var ab = go.AddComponent<ArticulationBody>();
                    ab.useGravity = false;
                    log.Drain();
                    go.SetActive(true);
                    ab.immovable = mode == 1;
                    Physics.SyncTransforms();
                    Step(1);
                    string err = log.Drain();
                    bool rayHit = Physics.Raycast(pos + Vector3.up * 3f, Vector3.down, out var rh, 6f) && rh.collider == mc;
                    bool dropHit = DropSphereHits(pos);
                    Row(file, $"mesh/{tag}-ray-drop-owner-valid",
                        $"[{B(rayHit)},{B(dropHit)},{B(mc.attachedArticulationBody == ab)},{B(mc.GeometryHolder.Type != UnityEngine.LowLevelPhysics.GeometryType.Invalid)},{Vec3(mc.bounds.size)}]");
                    Row(file, $"mesh/{tag}-err", Text(err));
                    DestroyImmediate(go);
                }

                // 2. Nonconvex MeshCollider on child ArticulationBody link and plain child GO under child link
                {
                    Vector3 pos = new Vector3(40f, 0f, 0f);
                    var rootGo = new GameObject("MeshTreeRoot");
                    rootGo.transform.position = pos;
                    rootGo.AddComponent<BoxCollider>();
                    var root = rootGo.AddComponent<ArticulationBody>();
                    root.immovable = true;

                    var childGo = new GameObject("MeshTreeChild");
                    childGo.SetActive(false);
                    childGo.transform.SetParent(rootGo.transform, false);
                    childGo.transform.localPosition = new Vector3(4f, 0f, 0f);
                    var childMc = childGo.AddComponent<MeshCollider>();
                    childMc.sharedMesh = lMesh;
                    childMc.convex = false;
                    var childAb = childGo.AddComponent<ArticulationBody>();
                    childAb.jointType = ArticulationJointType.FixedJoint;

                    var subGo = new GameObject("MeshSubCollider");
                    subGo.transform.SetParent(childGo.transform, false);
                    subGo.transform.localPosition = new Vector3(4f, 0f, 0f);
                    var subMc = subGo.AddComponent<MeshCollider>();
                    subMc.sharedMesh = lMesh;
                    subMc.convex = false;

                    log.Drain();
                    childGo.SetActive(true);
                    Physics.SyncTransforms();
                    Step(1);
                    string err = log.Drain();
                    bool hitChild = Physics.Raycast(childGo.transform.position + Vector3.up * 3f, Vector3.down, out var h1, 6f) && h1.collider == childMc;
                    bool hitSub = Physics.Raycast(subGo.transform.position + Vector3.up * 3f, Vector3.down, out var h2, 6f) && h2.collider == subMc;
                    Row(file, "mesh/child-and-sub",
                        $"[{B(hitChild)},{B(hitSub)},{B(childMc.attachedArticulationBody == childAb)},{B(subMc.attachedArticulationBody == childAb)}]");
                    Row(file, "mesh/child-and-sub-err", Text(err));
                    DestroyImmediate(rootGo);
                }

                // 3. Runtime MeshCollider.convex toggling: false -> true -> false
                {
                    Vector3 pos = new Vector3(60f, 0f, 0f);
                    var go = new GameObject("MeshToggle");
                    go.SetActive(false);
                    go.transform.position = pos;
                    var mc = go.AddComponent<MeshCollider>();
                    mc.sharedMesh = boxMesh;
                    mc.convex = false;
                    var ab = go.AddComponent<ArticulationBody>();
                    ab.mass = 2f;
                    log.Drain();
                    go.SetActive(true);
                    ab.immovable = true;
                    Physics.SyncTransforms();
                    Step(1);
                    string err1 = log.Drain();
                    bool ray1 = Physics.Raycast(pos + new Vector3(2f, 3f, 0f), Vector3.down, out var r1, 6f) && r1.collider == mc;
                    bool drop1 = DropSphereHits(pos + new Vector3(2f, 0.5f, 0f));
                    Vector3 com1 = ab.centerOfMass;
                    bool owner1 = mc.attachedArticulationBody == ab;

                    mc.convex = true;
                    Physics.SyncTransforms();
                    Step(1);
                    string err2 = log.Drain();
                    bool ray2 = Physics.Raycast(pos + new Vector3(2f, 3f, 0f), Vector3.down, out var r2, 6f) && r2.collider == mc;
                    bool drop2 = DropSphereHits(pos + new Vector3(2f, 0.5f, 0f));
                    Vector3 com2 = ab.centerOfMass;
                    bool owner2 = mc.attachedArticulationBody == ab;

                    mc.convex = false;
                    Physics.SyncTransforms();
                    Step(1);
                    string err3 = log.Drain();
                    bool ray3 = Physics.Raycast(pos + new Vector3(2f, 3f, 0f), Vector3.down, out var r3, 6f) && r3.collider == mc;
                    bool drop3 = DropSphereHits(pos + new Vector3(2f, 0.5f, 0f));
                    Vector3 com3 = ab.centerOfMass;
                    bool owner3 = mc.attachedArticulationBody == ab;

                    Row(file, "mesh/toggle-1-concave", $"[{B(ray1)},{B(drop1)},{B(owner1)},{Vec3(com1)}]");
                    Row(file, "mesh/toggle-1-err", Text(err1));
                    Row(file, "mesh/toggle-2-convex", $"[{B(ray2)},{B(drop2)},{B(owner2)},{Vec3(com2)}]");
                    Row(file, "mesh/toggle-2-err", Text(err2));
                    Row(file, "mesh/toggle-3-concave-again", $"[{B(ray3)},{B(drop3)},{B(owner3)},{Vec3(com3)}]");
                    Row(file, "mesh/toggle-3-err", Text(err3));
                    DestroyImmediate(go);
                }

                // 4. isTrigger + convex guards on ArticulationBody
                {
                    Vector3 pos = new Vector3(80f, 0f, 0f);
                    var go = new GameObject("MeshTriggerArt");
                    go.transform.position = pos;
                    var mc = go.AddComponent<MeshCollider>();
                    mc.sharedMesh = boxMesh;
                    mc.convex = true;
                    mc.isTrigger = true;
                    var ab = go.AddComponent<ArticulationBody>();
                    ab.immovable = true;
                    Physics.SyncTransforms();
                    Step(1);
                    log.Drain();

                    mc.convex = false;
                    string errConvexOff = log.Drain();
                    bool convexAfterOff = mc.convex;
                    bool trigAfterOff = mc.isTrigger;

                    mc.isTrigger = false;
                    mc.convex = false;
                    Physics.SyncTransforms();
                    Step(1);
                    log.Drain();
                    mc.isTrigger = true;
                    string errTrigOn = log.Drain();
                    bool convexAfterTrig = mc.convex;
                    bool trigAfterTrig = mc.isTrigger;

                    Row(file, "mesh/trigger-convex-off", $"[{B(convexAfterOff)},{B(trigAfterOff)}]");
                    Row(file, "mesh/trigger-convex-off-err", Text(errConvexOff));
                    Row(file, "mesh/trigger-on-concave", $"[{B(convexAfterTrig)},{B(trigAfterTrig)}]");
                    Row(file, "mesh/trigger-on-concave-err", Text(errTrigOn));
                    DestroyImmediate(go);
                }

                // 5. Nonconvex MeshCollider under ArticulationBody: disable/re-enable AB & reparent off/on AB
                {
                    Vector3 pos = new Vector3(100f, 0f, 0f);
                    var rootGo = new GameObject("MeshParentArt");
                    rootGo.transform.position = pos;
                    var ab = rootGo.AddComponent<ArticulationBody>();
                    ab.immovable = true;

                    var childGo = new GameObject("MeshChildPlain");
                    childGo.transform.SetParent(rootGo.transform, false);
                    var mc = childGo.AddComponent<MeshCollider>();
                    mc.sharedMesh = lMesh;
                    mc.convex = false;
                    Physics.SyncTransforms();
                    Step(1);
                    log.Drain();
                    bool hitUnderActive = Physics.Raycast(pos + Vector3.up * 3f, Vector3.down, out var hA, 6f) && hA.collider == mc;

                    // Disable ArticulationBody -> MeshCollider becomes static and hits
                    ab.enabled = false;
                    Physics.SyncTransforms();
                    Step(1);
                    string errDisabled = log.Drain();
                    bool hitUnderDisabled = Physics.Raycast(pos + Vector3.up * 3f, Vector3.down, out var hD, 6f) && hD.collider == mc;

                    // Re-enable ArticulationBody -> stops hitting
                    ab.enabled = true;
                    Physics.SyncTransforms();
                    Step(1);
                    string errReenabled = log.Drain();
                    bool hitUnderReenabled = Physics.Raycast(pos + Vector3.up * 3f, Vector3.down, out var hR, 6f) && hR.collider == mc;

                    // Reparent off ArticulationBody while shape-less, then toggle enabled to recreate as static
                    childGo.transform.SetParent(null, true);
                    Physics.SyncTransforms();
                    Step(1);
                    bool hitDetachedBeforeToggle = Physics.Raycast(pos + Vector3.up * 3f, Vector3.down, out var hDet0, 6f) && hDet0.collider == mc;
                    mc.enabled = false;
                    mc.enabled = true;
                    Physics.SyncTransforms();
                    Step(1);
                    bool hitDetachedAfterToggle = Physics.Raycast(pos + Vector3.up * 3f, Vector3.down, out var hDet1, 6f) && hDet1.collider == mc;

                    // Reparent live static MeshCollider back onto ArticulationBody -> stops hitting
                    childGo.transform.SetParent(rootGo.transform, true);
                    Physics.SyncTransforms();
                    Step(1);
                    bool hitReattached = Physics.Raycast(pos + Vector3.up * 3f, Vector3.down, out var hRe, 6f) && hRe.collider == mc;

                    Row(file, "mesh/lifecycle-hits",
                        $"[{B(hitUnderActive)},{B(hitUnderDisabled)},{B(hitUnderReenabled)},{B(hitDetachedBeforeToggle)},{B(hitDetachedAfterToggle)},{B(hitReattached)}]");
                    Row(file, "mesh/lifecycle-errs", $"[{Text(errDisabled)},{Text(errReenabled)}]");
                    DestroyImmediate(rootGo);
                }

                // 6. sharedMesh swap on nonconvex MeshCollider under ArticulationBody + empty mesh control
                {
                    Vector3 pos = new Vector3(120f, 0f, 0f);
                    var go = new GameObject("MeshSwapArt");
                    go.transform.position = pos;
                    var ab = go.AddComponent<ArticulationBody>();
                    ab.immovable = true;
                    var mc = go.AddComponent<MeshCollider>();
                    mc.convex = false;
                    Physics.SyncTransforms();
                    Step(1);
                    log.Drain();

                    var emptyMesh = new Mesh { name = "EmptyMesh" };
                    mc.sharedMesh = emptyMesh;
                    Physics.SyncTransforms();
                    Step(1);
                    string errEmpty = log.Drain();

                    mc.sharedMesh = boxMesh;
                    Physics.SyncTransforms();
                    Step(1);
                    string errSwap1 = log.Drain();

                    mc.sharedMesh = boxMesh2;
                    Physics.SyncTransforms();
                    Step(1);
                    string errSwap2 = log.Drain();

                    bool hitSwap = Physics.Raycast(pos + new Vector3(-2f, 3f, 0f), Vector3.down, out var hs, 6f) && hs.collider == mc;
                    Row(file, "mesh/swap-hit", B(hitSwap));
                    Row(file, "mesh/swap-errs", $"[{Text(errEmpty)},{Text(errSwap1)},{Text(errSwap2)}]");
                    DestroyImmediate(go);
                }

                // 7. TerrainCollider same-GameObject component conflict with ArticulationBody and Rigidbody
                {
                    var goAb = new GameObject("TerrainConflictAb");
                    goAb.AddComponent<ArticulationBody>();
                    log.Drain();
                    var tcOnAb = goAb.AddComponent<TerrainCollider>();
                    string errTcOnAb = log.Drain();

                    var goTc = new GameObject("TerrainConflictTc");
                    goTc.AddComponent<TerrainCollider>();
                    log.Drain();
                    var abOnTc = goTc.AddComponent<ArticulationBody>();
                    string errAbOnTc = log.Drain();

                    var goRb = new GameObject("TerrainConflictRb");
                    goRb.AddComponent<Rigidbody>();
                    log.Drain();
                    var tcOnRb = goRb.AddComponent<TerrainCollider>();
                    string errTcOnRb = log.Drain();

                    Row(file, "terrain/same-go-null", $"[{B(tcOnAb == null)},{B(abOnTc == null)},{B(tcOnRb == null)}]");
                    Row(file, "terrain/same-go-errs", $"[{Text(errTcOnAb)},{Text(errAbOnTc)},{Text(errTcOnRb)}]");
                    DestroyImmediate(goAb);
                    DestroyImmediate(goTc);
                    DestroyImmediate(goRb);
                }

                // 8. TerrainCollider on child GO under movable vs immovable ArticulationBody (with tree colliders)
                {
                    var tData = MakeFlatTerrainData(withTree: true, out var treePrefab);
                    for (int mode = 0; mode < 2; mode++)
                    {
                        string tag = mode == 0 ? "child-mov" : "child-immov";
                        Vector3 pos = new Vector3(150f + mode * 30f, 0f, 0f);
                        var rootGo = new GameObject("TerrainArtRoot_" + tag);
                        rootGo.transform.position = pos;
                        var ab = rootGo.AddComponent<ArticulationBody>();
                        ab.immovable = mode == 1;
                        ab.useGravity = false;

                        var childGo = new GameObject("TerrainArtChild_" + tag);
                        childGo.SetActive(false);
                        childGo.transform.SetParent(rootGo.transform, false);
                        var tc = childGo.AddComponent<TerrainCollider>();
                        tc.terrainData = tData;
                        log.Drain();
                        childGo.SetActive(true);
                        Physics.SyncTransforms();
                        Step(1);
                        string err = log.Drain();
                        bool surfaceRay = Physics.Raycast(pos + new Vector3(2f, 5f, 2f), Vector3.down, out var hSurf, 10f) && hSurf.collider == tc;
                        bool treeRay = Physics.Raycast(pos + new Vector3(5f, 5f, 5f), Vector3.down, out var hTree, 10f) && hTree.collider == tc;
                        bool dropHit = DropSphereHits(pos + new Vector3(2f, 1f, 2f));
                        Row(file, $"terrain/{tag}-rays-drop-owner-valid",
                            $"[{B(surfaceRay)},{B(treeRay)},{B(dropHit)},{B(tc.attachedArticulationBody == ab)},{B(tc.GeometryHolder.Type != UnityEngine.LowLevelPhysics.GeometryType.Invalid)}]");
                        Row(file, $"terrain/{tag}-err", Text(err));
                        DestroyImmediate(rootGo);
                    }

                    // 9. TerrainCollider under ArticulationBody: disable/re-enable AB & reparent off/on AB
                    {
                        Vector3 pos = new Vector3(220f, 0f, 0f);
                        var rootGo = new GameObject("TerrainParentArt");
                        rootGo.transform.position = pos;
                        var ab = rootGo.AddComponent<ArticulationBody>();
                        ab.immovable = true;

                        var childGo = new GameObject("TerrainChild");
                        childGo.SetActive(false);
                        childGo.transform.SetParent(rootGo.transform, false);
                        var tc = childGo.AddComponent<TerrainCollider>();
                        tc.terrainData = tData;
                        log.Drain();
                        childGo.SetActive(true);
                        Physics.SyncTransforms();
                        Step(1);
                        string errInit = log.Drain();
                        bool hitActive = Physics.Raycast(pos + new Vector3(2f, 5f, 2f), Vector3.down, out var h1, 10f) && h1.collider == tc;

                        // Disable ArticulationBody -> TerrainCollider becomes static and hits (surface + tree)
                        ab.enabled = false;
                        Physics.SyncTransforms();
                        Step(1);
                        string errDis = log.Drain();
                        bool hitDisabled = Physics.Raycast(pos + new Vector3(2f, 5f, 2f), Vector3.down, out var h2, 10f) && h2.collider == tc;
                        bool treeDisabled = Physics.Raycast(pos + new Vector3(5f, 5f, 5f), Vector3.down, out var h2t, 10f) && h2t.collider == tc;

                        // Re-enable ArticulationBody -> logs error and stops hitting
                        ab.enabled = true;
                        Physics.SyncTransforms();
                        Step(1);
                        string errReen = log.Drain();
                        bool hitReen = Physics.Raycast(pos + new Vector3(2f, 5f, 2f), Vector3.down, out var h3, 10f) && h3.collider == tc;

                        // Reparent off ArticulationBody (check before and after toggle)
                        childGo.transform.SetParent(null, true);
                        Physics.SyncTransforms();
                        Step(1);
                        bool hitDet0 = Physics.Raycast(pos + new Vector3(2f, 5f, 2f), Vector3.down, out var h4a, 10f) && h4a.collider == tc;
                        tc.enabled = false;
                        tc.enabled = true;
                        Physics.SyncTransforms();
                        Step(1);
                        string errDet = log.Drain();
                        bool hitDet1 = Physics.Raycast(pos + new Vector3(2f, 5f, 2f), Vector3.down, out var h4b, 10f) && h4b.collider == tc;

                        // Reparent live static TerrainCollider back onto ArticulationBody -> logs error and stops hitting
                        childGo.transform.SetParent(rootGo.transform, true);
                        Physics.SyncTransforms();
                        Step(1);
                        string errReatt = log.Drain();
                        bool hitReatt = Physics.Raycast(pos + new Vector3(2f, 5f, 2f), Vector3.down, out var h5, 10f) && h5.collider == tc;

                        Row(file, "terrain/lifecycle-hits",
                            $"[{B(hitActive)},{B(hitDisabled)},{B(treeDisabled)},{B(hitReen)},{B(hitDet0)},{B(hitDet1)},{B(hitReatt)}]");
                        Row(file, "terrain/lifecycle-errs", $"[{Text(errInit)},{Text(errDis)},{Text(errReen)},{Text(errDet)},{Text(errReatt)}]");
                        DestroyImmediate(rootGo);
                    }

                    // 10. Control: child TerrainCollider under Rigidbody (dynamic and kinematic)
                    for (int kin = 0; kin < 2; kin++)
                    {
                        string tag = kin == 0 ? "rb-dyn" : "rb-kin";
                        Vector3 pos = new Vector3(260f + kin * 30f, 0f, 0f);
                        var rootGo = new GameObject("TerrainRbRoot_" + tag);
                        rootGo.transform.position = pos;
                        var rb = rootGo.AddComponent<Rigidbody>();
                        rb.isKinematic = kin == 1;
                        rb.useGravity = false;

                        var childGo = new GameObject("TerrainRbChild_" + tag);
                        childGo.SetActive(false);
                        childGo.transform.SetParent(rootGo.transform, false);
                        var tc = childGo.AddComponent<TerrainCollider>();
                        tc.terrainData = tData;
                        log.Drain();
                        childGo.SetActive(true);
                        Physics.SyncTransforms();
                        Step(1);
                        string err = log.Drain();
                        bool hit = Physics.Raycast(pos + new Vector3(2f, 5f, 2f), Vector3.down, out var hr, 10f) && hr.collider == tc;
                        Row(file, $"terrain/{tag}-hit-owner", $"[{B(hit)},{B(tc.attachedRigidbody == rb)}]");
                        Row(file, $"terrain/{tag}-err", Text(err));
                        DestroyImmediate(rootGo);
                    }

                    if (treePrefab != null) DestroyImmediate(treePrefab);
                }

                Row(file, "complete", "true");
            }
        }
        finally
        {
            Application.logMessageReceived -= log.Note;
            EditorApplication.Exit(0);
        }
    }
}
