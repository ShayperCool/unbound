using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Tilemaps;

/// <summary>
/// Measures Unity 6000.0.71f1 2D collider skin lifecycle, query contact features, boundary
/// queries, and dynamic simulation contacts across non-Box 2D collider shapes (Circle, Capsule
/// Vertical/Horizontal, Polygon convex/concave/rotated/scaled, Edge edgeRadius 0 and >0,
/// Composite Outlines/Polygons Synchronous/Manual, Tilemap incremental/full) plus Box edgeRadius
/// controls. Writes values.jsonl into $NONBOXSKIN2D_OUT (tests/value_probe.py).
/// </summary>
public class NonBoxSkin2DProbe : MonoBehaviour
{
    const string Variable = "NONBOXSKIN2D_OUT";
    static StreamWriter output;

    static string F(float v) => float.IsNaN(v) ? "null" : v.ToString("R", CultureInfo.InvariantCulture);

    static string S(string v) => "\"" + (v ?? "none").Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";

    static void Row(string key, string json) => output.Write("{\"k\":" + S(key) + ",\"v\":" + json + "}\n");

    static string HitJson(RaycastHit2D hit)
    {
        string name = hit.collider ? hit.collider.name : "none";
        return "[" + S(name) + "," + F(hit.distance) + "," + F(hit.point.x) + "," + F(hit.point.y)
            + "," + F(hit.normal.x) + "," + F(hit.normal.y) + "," + F(hit.centroid.x) + "," + F(hit.centroid.y) + "]";
    }

    static string BoundsJson(Bounds b) =>
        "[" + F(b.center.x) + "," + F(b.center.y) + "," + F(b.size.x) + "," + F(b.size.y) + "]";

    static string DistJson(ColliderDistance2D d) =>
        "[" + (d.isValid ? 1 : 0) + "," + (d.isOverlapped ? 1 : 0) + "," + F(d.distance)
        + "," + F(d.pointA.x) + "," + F(d.pointA.y) + "," + F(d.pointB.x) + "," + F(d.pointB.y)
        + "," + F(d.normal.x) + "," + F(d.normal.y) + "]";

    static string ColliderNames(List<Collider2D> list)
    {
        var names = new List<string>(list.Count);
        for (int i = 0; i < list.Count; i++) names.Add(list[i] ? list[i].name : "null");
        names.Sort(StringComparer.Ordinal);
        var sb = new StringBuilder("[");
        for (int i = 0; i < names.Count; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append(S(names[i]));
        }
        sb.Append(']');
        return sb.ToString();
    }

    static string OverlapPointNames(Vector2 pt)
    {
        var list = new List<Collider2D>();
        Physics2D.OverlapPoint(pt, new ContactFilter2D().NoFilter(), list);
        return ColliderNames(list);
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        new GameObject("NonBoxSkin2DProbe").AddComponent<NonBoxSkin2DProbe>();
    }

    class ContactCollector : MonoBehaviour
    {
        public int enterCount;
        public int enterContactCount;
        public float enterAvgSep;
        public Vector2 enterAvgPoint, enterAvgNormal;
        public float enterSumNormalImp, enterSumTangentImp;

        void OnCollisionEnter2D(Collision2D c)
        {
            enterCount++;
            if (enterCount == 1)
            {
                int n = c.contactCount;
                enterContactCount = n;
                if (n > 0)
                {
                    Vector2 p = Vector2.zero, nrm = Vector2.zero;
                    float sep = 0f, ni = 0f, ti = 0f;
                    for (int i = 0; i < n; i++)
                    {
                        var cp = c.GetContact(i);
                        p += cp.point;
                        nrm += cp.normal;
                        sep += cp.separation;
                        ni += cp.normalImpulse;
                        ti += cp.tangentImpulse;
                    }
                    enterAvgPoint = p / n;
                    enterAvgNormal = nrm / n;
                    enterAvgSep = sep / n;
                    enterSumNormalImp = ni;
                    enterSumTangentImp = ti;
                }
            }
        }
    }

    static Tile MakeGridTile(List<UnityEngine.Object> cleanup, Sprite sprite = null)
    {
        if (sprite == null)
        {
            var tex = new Texture2D(4, 4);
            cleanup.Add(tex);
            sprite = Sprite.Create(tex, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 4f);
            cleanup.Add(sprite);
        }
        var tile = ScriptableObject.CreateInstance<Tile>();
        tile.sprite = sprite;
        tile.colliderType = Tile.ColliderType.Grid;
        cleanup.Add(tile);
        return tile;
    }

    void Start()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false));

        Physics2D.OverlapPoint(Vector2.zero);
        Physics2D.simulationMode = SimulationMode2D.Script;
        Physics2D.autoSyncTransforms = false;
        Physics2D.gravity = Vector2.zero;
        Physics2D.queriesHitTriggers = true;
        Physics2D.queriesStartInColliders = true;
        Physics2D.defaultContactOffset = 0.01f;

        RunClampingControls();
        RunPolygonLifecycle();
        RunEdgeLifecycle();
        RunCompositeLifecycle();
        RunTilemapLifecycle();
        RunCircleAndCapsuleLifecycle();
        RunBoundaryQueries();
        RunDynamicContacts();
        RunReviewControls();

        Physics2D.defaultContactOffset = 0.01f;
        output.Write("{\"k\":\"complete\",\"v\":true}\n");
        output.Dispose();
        output = null;
        EditorApplication.Exit(0);
    }

    // ------------------------------------------------------------------ 0. Clamping controls
    static void RunClampingControls()
    {
        float[] inputs = { -1f, 0f, 0.00005f, 0.0001f, 0.01f, 0.5f, 1f, 1.5f, 10f };
        var sb = new StringBuilder("[");
        for (int i = 0; i < inputs.Length; i++)
        {
            if (i > 0) sb.Append(',');
            Physics2D.defaultContactOffset = inputs[i];
            sb.Append(F(Physics2D.defaultContactOffset));
        }
        sb.Append(']');
        Row("clamp/defaultContactOffset", sb.ToString());
        Physics2D.defaultContactOffset = 0.01f;
    }

    // ------------------------------------------------------------------ 1. PolygonCollider2D lifecycle
    static void RunPolygonLifecycle()
    {
        var quad = new[] { new Vector2(-2f, -0.5f), new Vector2(2f, -0.5f), new Vector2(2f, 0.5f), new Vector2(-2f, 0.5f) };
        var quadWide = new[] { new Vector2(-2.1f, -0.5f), new Vector2(2.1f, -0.5f), new Vector2(2.1f, 0.5f), new Vector2(-2.1f, 0.5f) };
        string[] actions = {
            "none", "sync-before", "sync-after", "enable", "activate",
            "trigger", "trigger-same", "material", "density", "usedByEffector",
            "offset-same", "offset-edit", "points-same", "points-edit",
            "setpath-same", "setpath-edit", "pathcount-same", "pathcount-edit",
            "delaunay-same", "delaunay-edit", "createprimitive",
            "scale-same", "scale-edit", "rotation", "position",
            "body-static", "body-kinematic", "body-move",
            "clone", "clone-inactive", "disabled-geometry", "inactive-geometry", "initial-inactive"
        };

        foreach (float next in new[] { 0.001f, 0.1f })
        foreach (string action in actions)
        {
            string tag = "poly/" + F(next) + "/" + action;
            Physics2D.defaultContactOffset = 0.01f;
            var source = new GameObject("poly");
            if (action == "initial-inactive") source.SetActive(false);
            if (action == "body-move") source.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Kinematic;
            var col = source.AddComponent<PolygonCollider2D>();
            col.points = quad;
            if (action == "sync-before" || action == "body-move") Physics2D.SyncTransforms();

            Physics2D.defaultContactOffset = next;
            GameObject clone = null;
            PhysicsMaterial2D mat = null;
            switch (action)
            {
                case "sync-after": Physics2D.SyncTransforms(); break;
                case "enable": col.enabled = false; col.enabled = true; break;
                case "activate": source.SetActive(false); source.SetActive(true); break;
                case "trigger": col.isTrigger = true; break;
                case "trigger-same": col.isTrigger = false; break;
                case "material": mat = new PhysicsMaterial2D("skin") { friction = 0.61f }; col.sharedMaterial = mat; break;
                case "density": col.density = 2.5f; break;
                case "usedByEffector": col.usedByEffector = true; break;
                case "offset-same": col.offset = col.offset; break;
                case "offset-edit": col.offset = new Vector2(0f, 0.1f); break;
                case "points-same": col.points = quad; break;
                case "points-edit": col.points = quadWide; break;
                case "setpath-same": col.SetPath(0, quad); break;
                case "setpath-edit": col.SetPath(0, quadWide); break;
                case "pathcount-same": col.pathCount = 1; break;
                case "pathcount-edit":
                    col.pathCount = 2;
                    col.SetPath(1, new[] { new Vector2(-1f, -2f), new Vector2(1f, -2f), new Vector2(0f, -1f) });
                    break;
                case "delaunay-same": col.useDelaunayMesh = false; break;
                case "delaunay-edit": col.useDelaunayMesh = true; break;
                case "createprimitive": col.CreatePrimitive(4, new Vector2(2f, 0.5f), Vector2.zero); break;
                case "scale-same": source.transform.localScale = Vector3.one; break;
                case "scale-edit": source.transform.localScale = new Vector3(1.1f, 1f, 1f); break;
                case "rotation": source.transform.rotation = Quaternion.Euler(0f, 0f, 5f); break;
                case "position": source.transform.position = new Vector3(0f, 0.1f, 0f); break;
                case "body-static": source.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Static; break;
                case "body-kinematic": source.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Kinematic; break;
                case "body-move": source.transform.position = new Vector3(0f, 0.1f, 0f); break;
                case "clone":
                case "clone-inactive":
                    if (action == "clone-inactive") source.SetActive(false);
                    clone = Instantiate(source);
                    clone.name = "poly";
                    source.SetActive(false);
                    clone.SetActive(true);
                    col = clone.GetComponent<PolygonCollider2D>();
                    break;
                case "disabled-geometry": col.enabled = false; col.points = quadWide; col.enabled = true; break;
                case "inactive-geometry": source.SetActive(false); col.points = quadWide; source.SetActive(true); break;
                case "initial-inactive": source.SetActive(true); break;
            }
            Physics2D.SyncTransforms();

            var boxHit = Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(2f, 0.8f), 0f, Vector2.down, 5f);
            var circleHit = Physics2D.CircleCast(new Vector2(0f, 4f), 0.4f, Vector2.down, 5f);
            Row(tag + "/boxCast", HitJson(boxHit));
            Row(tag + "/circleCast", HitJson(circleHit));
            Row(tag + "/bounds", BoundsJson(col.bounds));
            Row(tag + "/shapeBoundsR1", BoundsJson(col.GetShapeBounds(null, true, true)));

            if (clone) DestroyImmediate(clone);
            DestroyImmediate(source);
            if (mat) DestroyImmediate(mat);
        }

        // Concave L-shape polygon + non-uniform scale & rotation control.
        foreach (float next in new[] { 0.001f, 0.1f })
        foreach (bool refresh in new[] { false, true })
        {
            string tag = "polyConcave/" + F(next) + "/" + (refresh ? "refreshed" : "retained");
            Physics2D.defaultContactOffset = 0.01f;
            var go = new GameObject("concave");
            go.transform.localScale = new Vector3(1.5f, 0.8f, 1f);
            go.transform.rotation = Quaternion.Euler(0f, 0f, 15f);
            var poly = go.AddComponent<PolygonCollider2D>();
            poly.points = new[]
            {
                new Vector2(-2f, -1f), new Vector2(2f, -1f), new Vector2(2f, 0f),
                new Vector2(0f, 0f), new Vector2(0f, 1f), new Vector2(-2f, 1f)
            };
            Physics2D.SyncTransforms();
            Physics2D.defaultContactOffset = next;
            if (refresh) { poly.enabled = false; poly.enabled = true; }
            Physics2D.SyncTransforms();

            Row(tag + "/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0.5f, 4f), new Vector2(0.8f, 0.6f), 0f, Vector2.down, 6f)));
            Row(tag + "/circleCast", HitJson(Physics2D.CircleCast(new Vector2(0.5f, 4f), 0.3f, Vector2.down, 6f)));
            Row(tag + "/shapeBoundsR1", BoundsJson(poly.GetShapeBounds(null, true, true)));
            DestroyImmediate(go);
        }
    }

    // ------------------------------------------------------------------ 2. EdgeCollider2D lifecycle
    static void RunEdgeLifecycle()
    {
        var pts = new[] { new Vector2(-2f, 0.5f), new Vector2(2f, 0.5f) };
        var ptsWide = new[] { new Vector2(-2.2f, 0.5f), new Vector2(2.2f, 0.5f) };
        string[] actions = {
            "none", "sync-after", "enable", "activate", "trigger", "material",
            "offset-same", "offset-edit", "edgeRadius-same", "edgeRadius-edit",
            "points-same", "points-edit", "setpoints-edit",
            "adjStartFlag", "adjStartPoint", "adjEndFlag", "adjEndPoint",
            "scale-same", "scale-edit", "rotation", "position",
            "body-static", "body-move", "clone", "initial-inactive"
        };

        foreach (float baseRadius in new[] { 0f, 0.05f })
        foreach (float next in new[] { 0.001f, 0.1f })
        foreach (string action in actions)
        {
            string tag = "edge/r" + F(baseRadius) + "/" + F(next) + "/" + action;
            Physics2D.defaultContactOffset = 0.01f;
            var source = new GameObject("edge");
            if (action == "initial-inactive") source.SetActive(false);
            if (action == "body-move") source.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Kinematic;
            var edge = source.AddComponent<EdgeCollider2D>();
            edge.points = pts;
            edge.edgeRadius = baseRadius;
            if (action == "body-move") Physics2D.SyncTransforms();

            Physics2D.defaultContactOffset = next;
            GameObject clone = null;
            PhysicsMaterial2D mat = null;
            switch (action)
            {
                case "sync-after": Physics2D.SyncTransforms(); break;
                case "enable": edge.enabled = false; edge.enabled = true; break;
                case "activate": source.SetActive(false); source.SetActive(true); break;
                case "trigger": edge.isTrigger = true; break;
                case "material": mat = new PhysicsMaterial2D("edgeMat") { friction = 0.5f }; edge.sharedMaterial = mat; break;
                case "offset-same": edge.offset = edge.offset; break;
                case "offset-edit": edge.offset = new Vector2(0f, 0.1f); break;
                case "edgeRadius-same": edge.edgeRadius = baseRadius; break;
                case "edgeRadius-edit": edge.edgeRadius = baseRadius + 0.02f; break;
                case "points-same": edge.points = pts; break;
                case "points-edit": edge.points = ptsWide; break;
                case "setpoints-edit": edge.SetPoints(new List<Vector2>(ptsWide)); break;
                case "adjStartFlag": edge.useAdjacentStartPoint = true; break;
                case "adjStartPoint": edge.adjacentStartPoint = new Vector2(-3f, 0.5f); break;
                case "adjEndFlag": edge.useAdjacentEndPoint = true; break;
                case "adjEndPoint": edge.adjacentEndPoint = new Vector2(3f, 0.5f); break;
                case "scale-same": source.transform.localScale = Vector3.one; break;
                case "scale-edit": source.transform.localScale = new Vector3(1.1f, 1f, 1f); break;
                case "rotation": source.transform.rotation = Quaternion.Euler(0f, 0f, 5f); break;
                case "position": source.transform.position = new Vector3(0f, 0.1f, 0f); break;
                case "body-static": source.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Static; break;
                case "body-move": source.transform.position = new Vector3(0f, 0.1f, 0f); break;
                case "clone":
                    clone = Instantiate(source);
                    clone.name = "edge";
                    source.SetActive(false);
                    clone.SetActive(true);
                    edge = clone.GetComponent<EdgeCollider2D>();
                    break;
                case "initial-inactive": source.SetActive(true); break;
            }
            Physics2D.SyncTransforms();

            Row(tag + "/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(2f, 0.8f), 0f, Vector2.down, 5f)));
            Row(tag + "/circleCast", HitJson(Physics2D.CircleCast(new Vector2(0f, 4f), 0.4f, Vector2.down, 5f)));
            Row(tag + "/rayCast", HitJson(Physics2D.Raycast(new Vector2(0f, 4f), Vector2.down, 5f)));
            Row(tag + "/bounds", BoundsJson(edge.bounds));
            Row(tag + "/shapeBoundsR1", BoundsJson(edge.GetShapeBounds(null, true, true)));

            if (clone) DestroyImmediate(clone);
            DestroyImmediate(source);
            if (mat) DestroyImmediate(mat);
        }
    }

    // ------------------------------------------------------------------ 3. CompositeCollider2D lifecycle
    static void RunCompositeLifecycle()
    {
        string[] actions = {
            "none", "sync-after", "enable", "activate", "trigger", "material",
            "offset-same", "offset-edit", "edgeRadius-same", "edgeRadius-edit",
            "geom-same", "geom-edit", "delaunay-same", "delaunay-edit",
            "vdist-same", "vdist-edit", "odist-same", "odist-edit",
            "source-edit", "body-move", "clone"
        };

        foreach (var geom in new[] { CompositeCollider2D.GeometryType.Outlines, CompositeCollider2D.GeometryType.Polygons })
        foreach (float next in new[] { 0.001f, 0.1f })
        foreach (string action in actions)
        {
            string tag = "comp/" + geom + "/" + F(next) + "/" + action;
            Physics2D.defaultContactOffset = 0.01f;
            var root = new GameObject("comp");
            var rb = root.AddComponent<Rigidbody2D>();
            rb.bodyType = RigidbodyType2D.Static;
            var src = root.AddComponent<BoxCollider2D>();
            src.size = new Vector2(4f, 1f);
            src.compositeOperation = Collider2D.CompositeOperation.Merge;
            var comp = root.AddComponent<CompositeCollider2D>();
            comp.geometryType = geom;
            comp.generationType = CompositeCollider2D.GenerationType.Synchronous;
            comp.edgeRadius = 0.05f;
            Physics2D.SyncTransforms();

            Physics2D.defaultContactOffset = next;
            GameObject clone = null;
            PhysicsMaterial2D mat = null;
            switch (action)
            {
                case "sync-after": Physics2D.SyncTransforms(); break;
                case "enable": comp.enabled = false; comp.enabled = true; break;
                case "activate": root.SetActive(false); root.SetActive(true); break;
                case "trigger": comp.isTrigger = true; break;
                case "material": mat = new PhysicsMaterial2D("compMat") { friction = 0.5f }; comp.sharedMaterial = mat; break;
                case "offset-same": comp.offset = comp.offset; break;
                case "offset-edit": comp.offset = new Vector2(0f, 0.1f); break;
                case "edgeRadius-same": comp.edgeRadius = 0.05f; break;
                case "edgeRadius-edit": comp.edgeRadius = 0.08f; break;
                case "geom-same": comp.geometryType = geom; break;
                case "geom-edit": comp.geometryType = geom == CompositeCollider2D.GeometryType.Outlines ? CompositeCollider2D.GeometryType.Polygons : CompositeCollider2D.GeometryType.Outlines; break;
                case "delaunay-same": comp.useDelaunayMesh = false; break;
                case "delaunay-edit": comp.useDelaunayMesh = true; break;
                case "vdist-same": comp.vertexDistance = comp.vertexDistance; break;
                case "vdist-edit": comp.vertexDistance = 0.002f; break;
                case "odist-same": comp.offsetDistance = comp.offsetDistance; break;
                case "odist-edit": comp.offsetDistance = 0.01f; break;
                case "source-edit": src.size = new Vector2(4.2f, 1f); break;
                case "body-move": root.transform.position = new Vector3(0f, 0.1f, 0f); break;
                case "clone":
                    clone = Instantiate(root);
                    clone.name = "comp";
                    root.SetActive(false);
                    clone.SetActive(true);
                    comp = clone.GetComponent<CompositeCollider2D>();
                    break;
            }
            Physics2D.SyncTransforms();

            Row(tag + "/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(2f, 0.8f), 0f, Vector2.down, 5f)));
            Row(tag + "/circleCast", HitJson(Physics2D.CircleCast(new Vector2(0f, 4f), 0.4f, Vector2.down, 5f)));
            Row(tag + "/rayCast", HitJson(Physics2D.Raycast(new Vector2(0f, 4f), Vector2.down, 5f)));
            Row(tag + "/shapeBoundsR1", BoundsJson(comp.GetShapeBounds(null, true, true)));

            if (clone) DestroyImmediate(clone);
            DestroyImmediate(root);
            if (mat) DestroyImmediate(mat);
        }

        // Manual generation mode controls: editing edgeRadius/source without vs with GenerateGeometry().
        foreach (var geom in new[] { CompositeCollider2D.GeometryType.Outlines, CompositeCollider2D.GeometryType.Polygons })
        foreach (float next in new[] { 0.001f, 0.1f })
        {
            string tag = "compManual/" + geom + "/" + F(next);
            Physics2D.defaultContactOffset = 0.01f;
            var root = new GameObject("compManual");
            root.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Static;
            var src = root.AddComponent<BoxCollider2D>();
            src.size = new Vector2(4f, 1f);
            src.compositeOperation = Collider2D.CompositeOperation.Merge;
            var comp = root.AddComponent<CompositeCollider2D>();
            comp.geometryType = geom;
            comp.generationType = CompositeCollider2D.GenerationType.Manual;
            comp.edgeRadius = 0.02f;
            comp.GenerateGeometry();
            Physics2D.SyncTransforms();

            Physics2D.defaultContactOffset = next;
            comp.edgeRadius = 0.08f;
            Physics2D.SyncTransforms();
            Row(tag + "/beforeGen/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(2f, 0.8f), 0f, Vector2.down, 5f)));
            Row(tag + "/beforeGen/shapeBoundsR1", BoundsJson(comp.GetShapeBounds(null, true, true)));

            comp.GenerateGeometry();
            Physics2D.SyncTransforms();
            Row(tag + "/afterGen/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(2f, 0.8f), 0f, Vector2.down, 5f)));
            Row(tag + "/afterGen/shapeBoundsR1", BoundsJson(comp.GetShapeBounds(null, true, true)));

            DestroyImmediate(root);
        }
    }

    // ------------------------------------------------------------------ 4. TilemapCollider2D lifecycle
    static void RunTilemapLifecycle()
    {
        var cleanup = new List<UnityEngine.Object>();
        var tile = MakeGridTile(cleanup);
        var twin = MakeGridTile(cleanup, tile.sprite);

        foreach (float next in new[] { 0.001f, 0.1f })
        {
            string tag = "tilemap/" + F(next);
            Physics2D.defaultContactOffset = 0.01f;
            var grid = new GameObject("grid", typeof(Grid));
            var layer = new GameObject("tilemap", typeof(Tilemap));
            layer.transform.SetParent(grid.transform, false);
            var map = layer.GetComponent<Tilemap>();
            map.SetTile(new Vector3Int(0, 0, 0), tile);
            map.SetTile(new Vector3Int(3, 0, 0), tile);
            var col = layer.AddComponent<TilemapCollider2D>();
            col.ProcessTilemapChanges();
            Physics2D.SyncTransforms();

            Physics2D.defaultContactOffset = next;

            // Retained no-ops: offset-same, extrusion-same, delaunay-same, identical twin tile.
            col.offset = Vector2.zero;
            col.extrusionFactor = 0f;
            col.useDelaunayMesh = false;
            map.SetTile(new Vector3Int(0, 0, 0), twin);
            col.ProcessTilemapChanges();
            Physics2D.SyncTransforms();
            Row(tag + "/retained/tile0/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0.5f, 4f), new Vector2(0.6f, 0.6f), 0f, Vector2.down, 5f)));
            Row(tag + "/retained/tile0/circleCast", HitJson(Physics2D.CircleCast(new Vector2(0.5f, 4f), 0.3f, Vector2.down, 5f)));

            // Incremental tile edit: remove+re-add tile at (3,0,0) and add new tile at (6,0,0).
            // Unchanged tile (0,0,0) keeps old 0.01 skin; changed/added tiles take `next` skin!
            map.SetTile(new Vector3Int(3, 0, 0), null);
            col.ProcessTilemapChanges();
            map.SetTile(new Vector3Int(3, 0, 0), tile);
            map.SetTile(new Vector3Int(6, 0, 0), tile);
            col.ProcessTilemapChanges();
            Physics2D.SyncTransforms();
            Row(tag + "/incremental/unchangedTile0/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0.5f, 4f), new Vector2(0.6f, 0.6f), 0f, Vector2.down, 5f)));
            Row(tag + "/incremental/unchangedTile0/circleCast", HitJson(Physics2D.CircleCast(new Vector2(0.5f, 4f), 0.3f, Vector2.down, 5f)));
            Row(tag + "/incremental/readdedTile3/boxCast", HitJson(Physics2D.BoxCast(new Vector2(3.5f, 4f), new Vector2(0.6f, 0.6f), 0f, Vector2.down, 5f)));
            Row(tag + "/incremental/readdedTile3/circleCast", HitJson(Physics2D.CircleCast(new Vector2(3.5f, 4f), 0.3f, Vector2.down, 5f)));
            Row(tag + "/incremental/addedTile6/boxCast", HitJson(Physics2D.BoxCast(new Vector2(6.5f, 4f), new Vector2(0.6f, 0.6f), 0f, Vector2.down, 5f)));

            // Full rebuild via extrusion edit refreshes ALL tiles including tile (0,0,0).
            col.extrusionFactor = 0.01f;
            Physics2D.SyncTransforms();
            Row(tag + "/extrusionEdit/tile0/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0.5f, 4f), new Vector2(0.6f, 0.6f), 0f, Vector2.down, 5f)));
            Row(tag + "/extrusionEdit/tile0/circleCast", HitJson(Physics2D.CircleCast(new Vector2(0.5f, 4f), 0.3f, Vector2.down, 5f)));

            DestroyImmediate(grid);
        }

        foreach (var obj in cleanup) if (obj) DestroyImmediate(obj);
    }

    // ------------------------------------------------------------------ 5. Circle & Capsule lifecycle (no polygon skin)
    static void RunCircleAndCapsuleLifecycle()
    {
        foreach (string kind in new[] { "circle", "capsuleV", "capsuleH", "circleSmall" })
        foreach (float next in new[] { 0.001f, 0.1f })
        foreach (bool rebuild in new[] { false, true })
        {
            string tag = "round/" + kind + "/" + F(next) + "/" + (rebuild ? "rebuilt" : "retained");
            Physics2D.defaultContactOffset = 0.01f;
            var go = new GameObject(kind);
            Collider2D col;
            if (kind == "circle" || kind == "circleSmall")
            {
                var c = go.AddComponent<CircleCollider2D>();
                c.radius = kind == "circleSmall" ? 0.04f : 0.5f;
                col = c;
            }
            else
            {
                var cap = go.AddComponent<CapsuleCollider2D>();
                cap.direction = kind == "capsuleV" ? CapsuleDirection2D.Vertical : CapsuleDirection2D.Horizontal;
                cap.size = kind == "capsuleV" ? new Vector2(0.8f, 1.6f) : new Vector2(1.6f, 0.8f);
                col = cap;
            }
            Physics2D.SyncTransforms();
            Physics2D.defaultContactOffset = next;
            if (rebuild) { col.enabled = false; col.enabled = true; }
            Physics2D.SyncTransforms();

            float castR = kind == "circleSmall" ? 0.04f : 0.4f;
            Row(tag + "/circleCast", HitJson(Physics2D.CircleCast(new Vector2(0f, 4f), castR, Vector2.down, 6f)));
            Row(tag + "/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(0.8f, 0.6f), 0f, Vector2.down, 6f)));
            Row(tag + "/capsuleCastV", HitJson(Physics2D.CapsuleCast(new Vector2(0f, 4f), new Vector2(0.6f, 1.0f), CapsuleDirection2D.Vertical, 0f, Vector2.down, 6f)));
            Row(tag + "/capsuleCastH", HitJson(Physics2D.CapsuleCast(new Vector2(0f, 4f), new Vector2(1.0f, 0.6f), CapsuleDirection2D.Horizontal, 0f, Vector2.down, 6f)));
            Row(tag + "/bounds", BoundsJson(col.bounds));
            Row(tag + "/shapeBoundsR1", BoundsJson(col.GetShapeBounds(null, true, true)));

            DestroyImmediate(go);
        }
    }

    // ------------------------------------------------------------------ 6. Boundary queries (Distance, Overlap, Raycast, Cast, ClosestPoint)
    static void RunBoundaryQueries()
    {
        // A) OverlapPoint & Raycast on BoxCollider2D(edgeRadius = 0.05) and stale-skin Polygon/Box/Edge/Composite!
        {
            Physics2D.defaultContactOffset = 0.01f;
            var boxR = new GameObject("boxR");
            var bc = boxR.AddComponent<BoxCollider2D>();
            bc.size = new Vector2(2f, 1f);
            bc.edgeRadius = 0.05f;
            Physics2D.SyncTransforms();

            // Points near top edge (y = 0.5, edgeRadius = 0.05 => boundary at y = 0.55)
            // and near corner (1, 0.5) along 45 deg: distance 0.048 inside, 0.052 outside!
            float diagIn = 0.048f / Mathf.Sqrt(2f);
            float diagOut = 0.052f / Mathf.Sqrt(2f);
            Row("boundary/boxEdgeR/ptFaceIn", OverlapPointNames(new Vector2(0f, 0.548f)));
            Row("boundary/boxEdgeR/ptFaceOut", OverlapPointNames(new Vector2(0f, 0.552f)));
            Row("boundary/boxEdgeR/ptCornerIn", OverlapPointNames(new Vector2(1f + diagIn, 0.5f + diagIn)));
            Row("boundary/boxEdgeR/ptCornerOut", OverlapPointNames(new Vector2(1f + diagOut, 0.5f + diagOut)));
            Row("boundary/boxEdgeR/rayOutside", HitJson(Physics2D.Raycast(new Vector2(0f, 2f), Vector2.down, 3f)));
            Row("boundary/boxEdgeR/rayStartInMargin", HitJson(Physics2D.Raycast(new Vector2(0f, 0.53f), Vector2.down, 2f)));
            Row("boundary/boxEdgeR/rayCorner", HitJson(Physics2D.Raycast(new Vector2(2f, 1.5f), new Vector2(-1f, -1f), 3f)));
            Row("boundary/boxEdgeR/closest", "[" + F(bc.ClosestPoint(new Vector2(0f, 2f)).x) + "," + F(bc.ClosestPoint(new Vector2(0f, 2f)).y) + "]");
            DestroyImmediate(boxR);
        }

        // B) Stale-skin PolygonCollider2D and BoxCollider2D (created at 0.01, then offset = 0.001 => effective radius = 0.009)
        foreach (bool isPoly in new[] { false, true })
        {
            string k = isPoly ? "poly" : "box";
            Physics2D.defaultContactOffset = 0.01f;
            var go = new GameObject("stale_" + k);
            if (isPoly)
            {
                var p = go.AddComponent<PolygonCollider2D>();
                p.points = new[] { new Vector2(-1f, -0.5f), new Vector2(1f, -0.5f), new Vector2(1f, 0.5f), new Vector2(-1f, 0.5f) };
            }
            else
            {
                go.AddComponent<BoxCollider2D>().size = new Vector2(2f, 1f);
            }
            Physics2D.SyncTransforms();
            Physics2D.defaultContactOffset = 0.001f;

            // Effective radius = 0.01 - 0.001 = 0.009: point at y = 0.505 is inside, y = 0.512 is outside!
            Row("boundary/staleDown_" + k + "/ptIn", OverlapPointNames(new Vector2(0f, 0.505f)));
            Row("boundary/staleDown_" + k + "/ptOut", OverlapPointNames(new Vector2(0f, 0.512f)));
            Row("boundary/staleDown_" + k + "/rayOut", HitJson(Physics2D.Raycast(new Vector2(0f, 2f), Vector2.down, 3f)));
            Row("boundary/staleDown_" + k + "/rayStartInMargin", HitJson(Physics2D.Raycast(new Vector2(0f, 0.505f), Vector2.down, 2f)));

            // Raise offset to 0.1 (m_radius 0.01 < 0.1): point at y = 0.505 should be outside!
            Physics2D.defaultContactOffset = 0.1f;
            Row("boundary/staleUp_" + k + "/ptAt0505", OverlapPointNames(new Vector2(0f, 0.505f)));
            Row("boundary/staleUp_" + k + "/rayOut", HitJson(Physics2D.Raycast(new Vector2(0f, 2f), Vector2.down, 3f)));
            DestroyImmediate(go);
        }

        // C) EdgeCollider2D OverlapPoint & Raycast with edgeRadius = 0.05 and stale skin (0.01 -> 0.001 and 0.01 -> 0.1)
        {
            Physics2D.defaultContactOffset = 0.01f;
            var go = new GameObject("edgeB");
            var edge = go.AddComponent<EdgeCollider2D>();
            edge.points = new[] { new Vector2(-1f, 0f), new Vector2(1f, 0f) };
            edge.edgeRadius = 0.05f;
            Physics2D.SyncTransforms();
            Row("boundary/edgeR005/ptIn", OverlapPointNames(new Vector2(0f, 0.048f)));
            Row("boundary/edgeR005/ptOut", OverlapPointNames(new Vector2(0f, 0.052f)));
            Row("boundary/edgeR005/rayOut", HitJson(Physics2D.Raycast(new Vector2(0f, 1f), Vector2.down, 2f)));
            Row("boundary/edgeR005/rayStartIn", HitJson(Physics2D.Raycast(new Vector2(0f, 0.03f), Vector2.down, 2f)));
            DestroyImmediate(go);

            Physics2D.defaultContactOffset = 0.01f;
            var go0 = new GameObject("edgeB0");
            var edge0 = go0.AddComponent<EdgeCollider2D>();
            edge0.points = new[] { new Vector2(-1f, 0f), new Vector2(1f, 0f) };
            edge0.edgeRadius = 0f;
            Physics2D.SyncTransforms();
            Physics2D.defaultContactOffset = 0.001f;
            Row("boundary/edgeStaleDown/pt005", OverlapPointNames(new Vector2(0f, 0.005f)));
            Row("boundary/edgeStaleDown/pt012", OverlapPointNames(new Vector2(0f, 0.012f)));
            Row("boundary/edgeStaleDown/rayOut", HitJson(Physics2D.Raycast(new Vector2(0f, 1f), Vector2.down, 2f)));
            Physics2D.defaultContactOffset = 0.1f;
            // ChainShape.TestPoint uses (m_radius - b2_polygonRadius)^2 = (-0.09)^2 = 0.0081!
            Row("boundary/edgeStaleUp/pt005", OverlapPointNames(new Vector2(0f, 0.05f)));
            Row("boundary/edgeStaleUp/pt010", OverlapPointNames(new Vector2(0f, 0.10f)));
            Row("boundary/edgeStaleUp/rayOut", HitJson(Physics2D.Raycast(new Vector2(0f, 1f), Vector2.down, 2f)));
            DestroyImmediate(go0);
        }

        // D) Distance, Overlap, and Collider2D.Cast across skin-band gaps for all non-Box pairs!
        // Place target A centered at origin (top core at y = 0.5) and probe B above it at gap values
        // relative to combined radii (rA + rB): +0.005 (outside skin), -0.004 (inside skin, outside core), -0.05 (core overlap).
        Physics2D.defaultContactOffset = 0.01f;
        var pairs = new (string name, string kindA, float offsetA, string kindB, float offsetB)[]
        {
            ("poly-poly/same01", "poly", 0.01f, "poly", 0.01f),
            ("poly-poly/stale01_010", "poly", 0.01f, "poly", 0.1f),
            ("poly-poly/stale01_0001", "poly", 0.01f, "poly", 0.001f),
            ("boxEdgeR-poly", "boxR", 0.01f, "poly", 0.01f),
            ("edge-poly", "edge", 0.01f, "poly", 0.01f),
            ("edgeR-poly", "edgeR", 0.01f, "poly", 0.01f),
            ("edgeR-circle", "edgeR", 0.01f, "circle", 0.01f),
            ("edgeR-capsuleV", "edgeR", 0.01f, "capsuleV", 0.01f),
            ("edgeR-capsuleH", "edgeR", 0.01f, "capsuleH", 0.01f),
            ("poly-circle/stale01_010", "poly", 0.01f, "circle", 0.1f),
            ("poly-capsuleV", "poly", 0.01f, "capsuleV", 0.01f),
            ("poly-capsuleH", "poly", 0.01f, "capsuleH", 0.01f),
            ("circle-capsuleV", "circle", 0.1f, "capsuleV", 0.1f),
            ("capsuleV-capsuleH", "capsuleV", 0.1f, "capsuleH", 0.1f),
            ("compOutlinesR-poly", "compOutR", 0.01f, "poly", 0.01f),
            ("compPolygons-capsuleV", "compPoly", 0.01f, "capsuleV", 0.01f),
            ("tilemap-poly", "tilemap", 0.01f, "poly", 0.01f),
        };

        var tileCleanup = new List<UnityEngine.Object>();
        var sharedTile = MakeGridTile(tileCleanup);

        foreach (var pair in pairs)
        {
            Physics2D.defaultContactOffset = pair.offsetA;
            var (rootA, colA, topA, radA) = MakeShape("A", pair.kindA, Vector2.zero, sharedTile);
            Physics2D.SyncTransforms();

            Physics2D.defaultContactOffset = pair.offsetB;
            var (rootB, colB, bottomB, radB) = MakeShape("B", pair.kindB, new Vector2(0f, 3f), sharedTile);
            Physics2D.SyncTransforms();

            // Cast B downward toward A with ignoreSiblingColliders = true (shared static body control)
            // and ignoreSiblingColliders = false (verifies actual cast hit across all non-Box pairs).
            var castHits = new RaycastHit2D[4];
            int castCount = colB.Cast(Vector2.down, castHits, 5f, true);
            Row("pair/" + pair.name + "/cast", HitJson(castCount > 0 ? castHits[0] : default));
            int castAllCount = colB.Cast(Vector2.down, castHits, 5f, false);
            Row("pair/" + pair.name + "/castHit", HitJson(castAllCount > 0 ? castHits[0] : default));

            // Test exact skin-band gaps: core distance = (radA + radB) + delta
            // where top of A's core is at topA and bottom of B's core is at posB.y - bottomB.
            // Note: for circle/capsule, topA/bottomB already exclude radius so core is at center/segment end!
            float[] deltas = { 0.005f, -0.004f, -0.05f };
            string[] dNames = { "outsideSkin", "insideSkin", "deepOverlap" };
            for (int di = 0; di < deltas.Length; di++)
            {
                float yB = topA + bottomB + radA + radB + deltas[di];
                rootB.transform.position = new Vector3(0f, yB, 0f);
                Physics2D.SyncTransforms();

                var d = Physics2D.Distance(colA, colB);
                Row("pair/" + pair.name + "/" + dNames[di] + "/dist", DistJson(d));

                var ov = new List<Collider2D>();
                colB.Overlap(new ContactFilter2D().NoFilter(), ov);
                Row("pair/" + pair.name + "/" + dNames[di] + "/overlap", ColliderNames(ov));

                // Cast starting at this exact skin-band position with queriesStartInColliders = true and false.
                Physics2D.queriesStartInColliders = true;
                int c1 = colB.Cast(Vector2.down, castHits, 2f, false);
                Row("pair/" + pair.name + "/" + dNames[di] + "/castStartIn1", HitJson(c1 > 0 ? castHits[0] : default));

                Physics2D.queriesStartInColliders = false;
                int c0 = colB.Cast(Vector2.down, castHits, 2f, false);
                Row("pair/" + pair.name + "/" + dNames[di] + "/castStartIn0", HitJson(c0 > 0 ? castHits[0] : default));
                Physics2D.queriesStartInColliders = true;
            }

            DestroyImmediate(rootB);
            DestroyImmediate(rootA);
        }

        foreach (var obj in tileCleanup) if (obj) DestroyImmediate(obj);
        Physics2D.defaultContactOffset = 0.01f;
    }

    // Returns (root, collider, coreTopFromOrigin, effectiveSurfaceRadius)
    static (GameObject, Collider2D, float, float) MakeShape(string name, string kind, Vector2 pos, Tile sharedTile)
    {
        float skin = Physics2D.defaultContactOffset;
        switch (kind)
        {
            case "poly":
            {
                var go = new GameObject(name);
                go.transform.position = pos;
                var p = go.AddComponent<PolygonCollider2D>();
                p.points = new[] { new Vector2(-1f, -0.5f), new Vector2(1f, -0.5f), new Vector2(1f, 0.5f), new Vector2(-1f, 0.5f) };
                return (go, p, 0.5f, skin);
            }
            case "boxR":
            {
                var go = new GameObject(name);
                go.transform.position = pos;
                var b = go.AddComponent<BoxCollider2D>();
                b.size = new Vector2(2f, 1f);
                b.edgeRadius = 0.05f;
                return (go, b, 0.5f, skin + 0.05f);
            }
            case "edge":
            case "edgeR":
            {
                float er = kind == "edgeR" ? 0.05f : 0f;
                var go = new GameObject(name);
                go.transform.position = pos;
                var e = go.AddComponent<EdgeCollider2D>();
                e.points = new[] { new Vector2(-1.5f, 0.5f), new Vector2(1.5f, 0.5f) };
                e.edgeRadius = er;
                return (go, e, 0.5f, skin + er);
            }
            case "circle":
            {
                var go = new GameObject(name);
                go.transform.position = pos;
                var c = go.AddComponent<CircleCollider2D>();
                c.radius = 0.5f;
                return (go, c, 0f, 0.5f);
            }
            case "capsuleV":
            {
                var go = new GameObject(name);
                go.transform.position = pos;
                var cap = go.AddComponent<CapsuleCollider2D>();
                cap.direction = CapsuleDirection2D.Vertical;
                cap.size = new Vector2(0.8f, 1.6f); // radius = 0.4, half segment = 0.4
                return (go, cap, 0.4f, 0.4f);
            }
            case "capsuleH":
            {
                var go = new GameObject(name);
                go.transform.position = pos;
                var cap = go.AddComponent<CapsuleCollider2D>();
                cap.direction = CapsuleDirection2D.Horizontal;
                cap.size = new Vector2(1.6f, 0.8f); // radius = 0.4, vertical segment half = 0
                return (go, cap, 0f, 0.4f);
            }
            case "compOutR":
            case "compPoly":
            {
                var go = new GameObject(name);
                go.transform.position = pos;
                go.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Static;
                var src = go.AddComponent<BoxCollider2D>();
                src.size = new Vector2(4f, 1f);
                src.compositeOperation = Collider2D.CompositeOperation.Merge;
                var comp = go.AddComponent<CompositeCollider2D>();
                comp.geometryType = kind == "compOutR" ? CompositeCollider2D.GeometryType.Outlines : CompositeCollider2D.GeometryType.Polygons;
                comp.edgeRadius = kind == "compOutR" ? 0.05f : 0f;
                return (go, comp, 0.5f, skin + (kind == "compOutR" ? 0.05f : 0f));
            }
            case "tilemap":
            {
                var grid = new GameObject(name + "_grid", typeof(Grid));
                grid.transform.position = pos + new Vector2(-0.5f, -0.5f);
                var layer = new GameObject(name, typeof(Tilemap));
                layer.transform.SetParent(grid.transform, false);
                var map = layer.GetComponent<Tilemap>();
                map.SetTile(new Vector3Int(0, 0, 0), sharedTile);
                var tc = layer.AddComponent<TilemapCollider2D>();
                tc.ProcessTilemapChanges();
                return (grid, tc, 0.5f, skin);
            }
            default:
                throw new InvalidOperationException(kind);
        }
    }

    // ------------------------------------------------------------------ 7. Dynamic contacts & settling across shapes and defaultContactOffset
    static void RunDynamicContacts()
    {
        Physics2D.gravity = new Vector2(0f, -9.81f);
        var tileCleanup = new List<UnityEngine.Object>();
        var sharedTile = MakeGridTile(tileCleanup);

        var cases = new (string name, string groundKind, float groundOffset, string bodyKind, float bodyOffset)[]
        {
            ("polyOnPoly_001", "poly", 0.01f, "poly", 0.01f),
            ("polyOnPoly_010", "poly", 0.1f, "poly", 0.1f),
            ("polyOnPoly_stale001_010", "poly", 0.01f, "poly", 0.1f),
            ("boxROnPoly_001", "poly", 0.01f, "boxR", 0.01f),
            ("circleOnPoly_010", "poly", 0.1f, "circle", 0.1f),
            ("capsuleVOnEdgeR_001", "edgeR", 0.01f, "capsuleV", 0.01f),
            ("capsuleHOnEdge_010", "edge", 0.1f, "capsuleH", 0.1f),
            ("polyOnEdgeR_001", "edgeR", 0.01f, "poly", 0.01f),
            ("polyOnCompOutR_001", "compOutR", 0.01f, "poly", 0.01f),
            ("circleOnCompPoly_010", "compPoly", 0.1f, "circle", 0.1f),
            ("polyOnTilemap_010", "tilemap", 0.1f, "poly", 0.1f),
        };

        foreach (var c in cases)
        {
            Physics2D.defaultContactOffset = c.groundOffset;
            var (groundRoot, groundCol, topG, radG) = MakeShape("ground", c.groundKind, Vector2.zero, sharedTile);
            Physics2D.SyncTransforms();

            Physics2D.defaultContactOffset = c.bodyOffset;
            var (bodyRoot, bodyCol, botB, radB) = MakeShape("mover", c.bodyKind, Vector2.zero, sharedTile);
            bodyRoot.transform.position = new Vector3(0f, topG + botB + radG + radB + 0.15f, 0f);
            var rb = bodyRoot.AddComponent<Rigidbody2D>();
            rb.bodyType = RigidbodyType2D.Dynamic;
            rb.freezeRotation = true;
            rb.sleepMode = RigidbodySleepMode2D.NeverSleep;
            var collector = bodyRoot.AddComponent<ContactCollector>();
            Physics2D.SyncTransforms();

            for (int step = 0; step < 60; step++)
                Physics2D.Simulate(0.02f);

            var contacts = new List<ContactPoint2D>();
            int n = bodyCol.GetContacts(contacts);
            float avgPointY = 0f, avgSep = 0f, sumNImp = 0f, sumTImp = 0f;
            Vector2 avgNormal = Vector2.zero;
            for (int i = 0; i < n; i++)
            {
                avgPointY += contacts[i].point.y;
                avgNormal += contacts[i].normal;
                avgSep += contacts[i].separation;
                sumNImp += contacts[i].normalImpulse;
                sumTImp += contacts[i].tangentImpulse;
            }
            if (n > 0) { avgPointY /= n; avgNormal /= n; avgSep /= n; }

            Row("dyn/" + c.name + "/enter", "[" + collector.enterCount + "," + collector.enterContactCount
                + "," + F(collector.enterAvgPoint.y) + "," + F(collector.enterAvgNormal.x) + "," + F(collector.enterAvgNormal.y)
                + "," + F(collector.enterAvgSep) + "," + F(collector.enterSumNormalImp) + "," + F(collector.enterSumTangentImp) + "]");
            Row("dyn/" + c.name + "/settled", "[" + F(rb.position.x) + "," + F(rb.position.y) + "," + F(rb.linearVelocity.y)
                + "," + n + "," + F(avgPointY) + "," + F(avgNormal.x) + "," + F(avgNormal.y)
                + "," + F(avgSep) + "," + F(sumNImp) + "," + F(sumTImp) + "]");

            DestroyImmediate(bodyRoot);
            DestroyImmediate(groundRoot);
        }

        foreach (var obj in tileCleanup) if (obj) DestroyImmediate(obj);
        Physics2D.gravity = Vector2.zero;
        Physics2D.defaultContactOffset = 0.01f;
    }

    // ------------------------------------------------------------------ 8. Additional parity controls
    static void RunReviewControls()
    {
        Physics2D.gravity = Vector2.zero;
        Physics2D.defaultContactOffset = 0.01f;
        Physics2D.queriesStartInColliders = true;

        // 8A) CompositeCollider2D.enabled writes observed before and after SyncTransforms,
        // plus GameObject.SetActive(false/true) control.
        foreach (var geom in new[] { CompositeCollider2D.GeometryType.Outlines, CompositeCollider2D.GeometryType.Polygons })
        {
            string tag = "compEnabled/" + geom;
            Physics2D.defaultContactOffset = 0.01f;
            var root = new GameObject("compEn");
            root.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Static;
            var src = root.AddComponent<BoxCollider2D>();
            src.size = new Vector2(4f, 1f);
            src.compositeOperation = Collider2D.CompositeOperation.Merge;
            var comp = root.AddComponent<CompositeCollider2D>();
            comp.geometryType = geom;
            comp.generationType = CompositeCollider2D.GenerationType.Synchronous;
            comp.edgeRadius = 0.05f;
            Physics2D.SyncTransforms();

            comp.enabled = false;
            Row(tag + "/disableBeforeSync", "[" + (comp.enabled ? 1 : 0) + "," + (comp.isActiveAndEnabled ? 1 : 0) + "]");
            Row(tag + "/disableBeforeSync/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(2f, 0.8f), 0f, Vector2.down, 5f)));

            Physics2D.SyncTransforms();
            Row(tag + "/disableAfterSync", "[" + (comp.enabled ? 1 : 0) + "," + (comp.isActiveAndEnabled ? 1 : 0) + "]");
            Row(tag + "/disableAfterSync/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(2f, 0.8f), 0f, Vector2.down, 5f)));

            root.SetActive(false);
            Physics2D.SyncTransforms();
            Row(tag + "/inactive", "[" + (comp.enabled ? 1 : 0) + "," + (comp.isActiveAndEnabled ? 1 : 0) + "]");
            Row(tag + "/inactive/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(2f, 0.8f), 0f, Vector2.down, 5f)));

            root.SetActive(true);
            comp.enabled = true;
            Physics2D.SyncTransforms();
            Row(tag + "/reactivated", "[" + (comp.enabled ? 1 : 0) + "," + (comp.isActiveAndEnabled ? 1 : 0) + "]");
            Row(tag + "/reactivated/boxCast", HitJson(Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(2f, 0.8f), 0f, Vector2.down, 5f)));

            DestroyImmediate(root);
        }

        // 8B) Rounded regular octagon TestPoint control (obtuse vertex angle 135 deg).
        {
            Physics2D.defaultContactOffset = 0.06f;
            var go = new GameObject("oct");
            var poly = go.AddComponent<PolygonCollider2D>();
            poly.CreatePrimitive(8);
            Physics2D.SyncTransforms();
            Physics2D.defaultContactOffset = 0.01f; // effective margin = 0.05

            // Determine CCW vertex order directly from polygon points.
            var pts = poly.points;
            float area2 = 0f;
            for (int i = 0; i < pts.Length; i++)
            {
                var a = pts[i];
                var b = pts[(i + 1) % pts.Length];
                area2 += a.x * b.y - b.x * a.y;
            }
            if (area2 < 0f) Array.Reverse(pts);
            var v0 = pts[0];
            var v1 = pts[1];
            var v2 = pts[2];
            var t0 = (v1 - v0).normalized;
            var n0 = new Vector2(t0.y, -t0.x);
            var t1 = (v2 - v1).normalized;
            var n1 = new Vector2(t1.y, -t1.x);

            Row("octagon/obtuseEarlyOut", OverlapPointNames(v1 + 0.04f * t1 + 0.045f * n1));
            Row("octagon/edge0MidIn", OverlapPointNames(0.5f * (v0 + v1) + 0.045f * n0));
            Row("octagon/edge1MidIn", OverlapPointNames(0.5f * (v1 + v2) + 0.045f * n1));
            Row("octagon/edge1MidOut", OverlapPointNames(0.5f * (v1 + v2) + 0.055f * n1));
            Row("octagon/vertex01In", OverlapPointNames(v1 + 0.045f * (n0 + n1).normalized));
            DestroyImmediate(go);
        }

        // 8C) Diagonal corner-to-corner rounded polygon contacts (Count > 2): Distance, Overlap,
        // initial-overlap Cast, and dynamic impact.
        var cornerCases = new (string name, string kindA, float offA, string kindB, float offB, float dx, float dy)[]
        {
            ("boxR-box", "boxR", 0.01f, "box", 0.01f, 2.02f, 1.02f),
            ("boxR-poly", "boxR", 0.01f, "poly", 0.01f, 2.02f, 1.02f),
            ("stalePoly-poly", "poly", 0.06f, "poly", 0.01f, 2.02f, 1.02f),
            ("boxR-box-miss", "boxR", 0.01f, "box", 0.01f, 2.06f, 1.06f),
        };
        foreach (var cc in cornerCases)
        {
            Physics2D.defaultContactOffset = cc.offA;
            var goA = new GameObject("cA");
            Collider2D colA;
            if (cc.kindA == "boxR")
            {
                var b = goA.AddComponent<BoxCollider2D>();
                b.size = new Vector2(2f, 1f);
                b.edgeRadius = 0.05f;
                colA = b;
            }
            else
            {
                var p = goA.AddComponent<PolygonCollider2D>();
                p.points = new[] { new Vector2(-1f, -0.5f), new Vector2(1f, -0.5f), new Vector2(1f, 0.5f), new Vector2(-1f, 0.5f) };
                colA = p;
            }
            Physics2D.SyncTransforms();

            Physics2D.defaultContactOffset = cc.offB;
            var goB = new GameObject("cB");
            goB.transform.position = new Vector3(cc.dx, cc.dy, 0f);
            Collider2D colB;
            if (cc.kindB == "box")
            {
                var b = goB.AddComponent<BoxCollider2D>();
                b.size = new Vector2(2f, 1f);
                colB = b;
            }
            else
            {
                var p = goB.AddComponent<PolygonCollider2D>();
                p.points = new[] { new Vector2(-1f, -0.5f), new Vector2(1f, -0.5f), new Vector2(1f, 0.5f), new Vector2(-1f, 0.5f) };
                colB = p;
            }
            Physics2D.SyncTransforms();

            Row("corner/" + cc.name + "/dist", DistJson(Physics2D.Distance(colA, colB)));
            var ov = new List<Collider2D>();
            colB.Overlap(new ContactFilter2D().NoFilter(), ov);
            Row("corner/" + cc.name + "/overlap", ColliderNames(ov));
            var hits = new RaycastHit2D[4];
            int hc = colB.Cast(new Vector2(-1f, -1f).normalized, hits, 2f, false);
            Row("corner/" + cc.name + "/cast", HitJson(hc > 0 ? hits[0] : default));

            if (cc.name != "boxR-box-miss")
            {
                goB.transform.position = new Vector3(2.08f, 1.08f, 0f);
                var rb = goB.AddComponent<Rigidbody2D>();
                rb.bodyType = RigidbodyType2D.Dynamic;
                rb.freezeRotation = true;
                rb.sleepMode = RigidbodySleepMode2D.NeverSleep;
                rb.linearVelocity = new Vector2(-1f, -1f);
                var collector = goB.AddComponent<ContactCollector>();
                Physics2D.SyncTransforms();

                for (int step = 0; step < 10; step++)
                    Physics2D.Simulate(0.02f);

                Row("corner/" + cc.name + "/dynEnter", "[" + collector.enterCount + "," + collector.enterContactCount
                    + "," + F(collector.enterAvgPoint.x) + "," + F(collector.enterAvgPoint.y)
                    + "," + F(collector.enterAvgNormal.x) + "," + F(collector.enterAvgNormal.y)
                    + "," + F(collector.enterAvgSep) + "," + F(collector.enterSumNormalImp) + "]");
                Row("corner/" + cc.name + "/dynEnd", "[" + F(rb.position.x) + "," + F(rb.position.y)
                    + "," + F(rb.linearVelocity.x) + "," + F(rb.linearVelocity.y) + "]");
            }

            DestroyImmediate(goB);
            DestroyImmediate(goA);
        }

        // 8D) EdgeCollider2D internal seam & adjacent-start-point controls across edgeRadius and defaultContactOffset.
        var seamCases = new (string name, float edgeR, float buildOff, float liveOff, bool adjStart)[]
        {
            ("r0_off001", 0f, 0.01f, 0.01f, false),
            ("r005_off001", 0.05f, 0.01f, 0.01f, false),
            ("r0_staleDown", 0f, 0.01f, 0.001f, false),
            ("r005_staleUp", 0.05f, 0.01f, 0.1f, false),
            ("adjStart_r0", 0f, 0.01f, 0.01f, true),
            ("adjStart_r005", 0.05f, 0.01f, 0.01f, true),
        };
        Physics2D.gravity = new Vector2(0f, -9.81f);
        var zeroFric = new PhysicsMaterial2D("zeroFric") { friction = 0f, bounciness = 0f };
        foreach (var sc in seamCases)
        {
            Physics2D.defaultContactOffset = sc.buildOff;
            var floorGo = new GameObject("seamFloor");
            var edge = floorGo.AddComponent<EdgeCollider2D>();
            edge.sharedMaterial = zeroFric;
            edge.edgeRadius = sc.edgeR;
            if (sc.adjStart)
            {
                edge.points = new[] { new Vector2(0f, 0f), new Vector2(2f, 0f) };
                edge.useAdjacentStartPoint = true;
                edge.adjacentStartPoint = new Vector2(-2f, 0f);
            }
            else
            {
                edge.points = new[] { new Vector2(-2f, 0f), new Vector2(0f, 0f), new Vector2(2f, 0f) };
            }
            Physics2D.SyncTransforms();

            var boxGo = new GameObject("seamSlider");
            var box = boxGo.AddComponent<BoxCollider2D>();
            box.size = new Vector2(0.6f, 0.6f);
            box.sharedMaterial = zeroFric;
            float startX = sc.adjStart ? -0.35f : -0.8f;
            float startY = 0.3f + sc.edgeR + sc.buildOff * 2f;
            boxGo.transform.position = new Vector3(startX, startY, 0f);
            Physics2D.SyncTransforms();

            Physics2D.defaultContactOffset = sc.liveOff;
            // Distance probe right over the internal / start vertex at overlapping skin depth.
            boxGo.transform.position = new Vector3(-0.305f, 0.3f + sc.edgeR + sc.buildOff + 0.005f, 0f);
            Physics2D.SyncTransforms();
            Row("seam/" + sc.name + "/dist", DistJson(Physics2D.Distance(edge, box)));

            // Dynamic slide across x = 0.
            boxGo.transform.position = new Vector3(startX, startY + 0.02f, 0f);
            var rb = boxGo.AddComponent<Rigidbody2D>();
            rb.bodyType = RigidbodyType2D.Dynamic;
            rb.freezeRotation = true;
            rb.sleepMode = RigidbodySleepMode2D.NeverSleep;
            rb.linearVelocity = new Vector2(2f, 0f);
            Physics2D.SyncTransforms();

            float minVx = 2f;
            for (int step = 0; step < 35; step++)
            {
                Physics2D.Simulate(0.02f);
                if (rb.linearVelocity.x < minVx) minVx = rb.linearVelocity.x;
            }
            Row("seam/" + sc.name + "/slide", "[" + F(rb.position.x) + "," + F(rb.position.y)
                + "," + F(rb.linearVelocity.x) + "," + F(rb.linearVelocity.y) + "," + F(minVx) + "]");

            DestroyImmediate(boxGo);
            DestroyImmediate(floorGo);
        }
        DestroyImmediate(zeroFric);
        Physics2D.gravity = Vector2.zero;
        Physics2D.defaultContactOffset = 0.01f;

        // 8E) Multi-fixture colliders under queriesStartInColliders = true vs false.
        {
            var cleanup = new List<UnityEngine.Object>();
            var tile = MakeGridTile(cleanup);
            var grid = new GameObject("multiGrid", typeof(Grid));
            var layer = new GameObject("multiTilemap", typeof(Tilemap));
            layer.transform.SetParent(grid.transform, false);
            var map = layer.GetComponent<Tilemap>();
            map.SetTile(new Vector3Int(0, 0, 0), tile);
            map.SetTile(new Vector3Int(2, 0, 0), tile);
            var tc = layer.AddComponent<TilemapCollider2D>();
            tc.ProcessTilemapChanges();
            Physics2D.SyncTransforms();

            Physics2D.queriesStartInColliders = true;
            Row("startInMulti/tilemap/startIn1", HitJson(Physics2D.BoxCast(new Vector2(0.5f, 0.5f), new Vector2(0.2f, 0.2f), 0f, Vector2.right, 5f)));
            Physics2D.queriesStartInColliders = false;
            Row("startInMulti/tilemap/startIn0", HitJson(Physics2D.BoxCast(new Vector2(0.5f, 0.5f), new Vector2(0.2f, 0.2f), 0f, Vector2.right, 5f)));
            Physics2D.queriesStartInColliders = true;
            DestroyImmediate(grid);
            foreach (var obj in cleanup) if (obj) DestroyImmediate(obj);

            var polyGo = new GameObject("multiPoly");
            var poly = polyGo.AddComponent<PolygonCollider2D>();
            poly.pathCount = 2;
            poly.SetPath(0, new[] { new Vector2(-0.5f, -0.5f), new Vector2(0.5f, -0.5f), new Vector2(0.5f, 0.5f), new Vector2(-0.5f, 0.5f) });
            poly.SetPath(1, new[] { new Vector2(2.5f, -0.5f), new Vector2(3.5f, -0.5f), new Vector2(3.5f, 0.5f), new Vector2(2.5f, 0.5f) });
            Physics2D.SyncTransforms();

            Physics2D.queriesStartInColliders = true;
            Row("startInMulti/poly2path/startIn1", HitJson(Physics2D.BoxCast(new Vector2(0f, 0f), new Vector2(0.2f, 0.2f), 0f, Vector2.right, 5f)));
            Physics2D.queriesStartInColliders = false;
            Row("startInMulti/poly2path/startIn0", HitJson(Physics2D.BoxCast(new Vector2(0f, 0f), new Vector2(0.2f, 0.2f), 0f, Vector2.right, 5f)));
            Physics2D.queriesStartInColliders = true;
            DestroyImmediate(polyGo);
        }

        Physics2D.defaultContactOffset = 0.01f;
    }
}
