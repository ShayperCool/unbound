using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using Object = UnityEngine.Object;

public static class EditorTransformBoundsProbe
{
    const string OutputVariable = "EDITOR_TRANSFORM_BOUNDS_OUT";

    [Serializable]
    struct NumberRow { public string k; public float[] v; }

    [Serializable]
    struct TextRow { public string k; public string v; }

    [InitializeOnLoadMethod]
    static void RecordInEngine()
    {
        if (Environment.GetEnvironmentVariable("EDITOR_TRANSFORM_BOUNDS_ENGINE") == "1") Record();
    }

    public static void Record()
    {
        string output = Environment.GetEnvironmentVariable(OutputVariable);
        if (!string.IsNullOrEmpty(output)) EditorApplication.delayCall += () => Sample(output);
    }

    static void Sample(string output)
    {
        var rows = new List<string>();
        var root = new GameObject("Bounds parent");
        var child = new GameObject("Bounds child");
        var b = new Bounds(new Vector3(2, -3, 5), new Vector3(4, 6, 10));

        void SampleResult(string key, Func<Bounds> read)
        {
            try
            {
                var value = read();
                var c = value.center;
                var e = value.extents;
                var components = new[] { c.x, c.y, c.z, e.x, e.y, e.z };
                if (Array.Exists(components, x => float.IsNaN(x) || float.IsInfinity(x)))
                    rows.Add(JsonUtility.ToJson(new TextRow { k = key,
                        v = string.Join(",", Array.ConvertAll(components, x => x.ToString("R", CultureInfo.InvariantCulture))) }));
                else
                    rows.Add(JsonUtility.ToJson(new NumberRow { k = key, v = components }));
            }
            catch (Exception ex)
            {
                rows.Add(JsonUtility.ToJson(new TextRow { k = key, v = ex.GetType().Name }));
            }
        }

        void SampleBounds(string key, Bounds bounds, Transform target) =>
            SampleResult(key, () => InternalEditorUtility.TransformBounds(bounds, target));

        SampleBounds("identity", b, root.transform);
        SampleBounds("identity.negativeExtents", new Bounds(b.center, new Vector3(-4, 6, -10)), root.transform);
        SampleBounds("identity.zero", new Bounds(b.center, Vector3.zero), root.transform);
        SampleBounds("identity.nan", new Bounds(new Vector3(float.NaN, 3, 5), b.size), root.transform);
        SampleBounds("identity.infinity", new Bounds(b.center, new Vector3(float.PositiveInfinity, 6, 10)), root.transform);
        var huge = b;
        huge.extents = new Vector3(float.MaxValue, 1, 2);
        SampleBounds("identity.maxExtent", huge, root.transform);
        var renderer = root.AddComponent<MeshRenderer>();
        renderer.localBounds = huge;
        SampleResult("renderer.local.maxExtent", () => renderer.localBounds);
        SampleResult("renderer.world.maxExtent", () => renderer.bounds);

        root.transform.localPosition = new Vector3(7, 11, -13);
        root.transform.localScale = new Vector3(3, -2, 4);
        SampleBounds("mirrorScale", b, root.transform);
        root.transform.localRotation = Quaternion.Euler(23, 37, 61);
        SampleBounds("rotation", b, root.transform);
        SampleBounds("rotation.negativeExtents", new Bounds(b.center, new Vector3(-4, 6, -10)), root.transform);
        child.transform.SetParent(root.transform, false);
        child.transform.localPosition = new Vector3(-5, 3, 9);
        child.transform.localRotation = Quaternion.Euler(17, -49, 11);
        child.transform.localScale = new Vector3(0.5f, 4, 2);
        SampleBounds("hierarchy.shear", b, child.transform);
        child.transform.localScale = new Vector3(0, 4, -2);
        SampleBounds("hierarchy.collapsed", b, child.transform);
        SampleBounds("hierarchy.point", new Bounds(b.center, Vector3.zero), child.transform);

        root.transform.localPosition = Vector3.zero;
        root.transform.localRotation = Quaternion.identity;
        root.transform.localScale = new Vector3(float.MaxValue, 1, 1);
        child.transform.localPosition = Vector3.zero;
        child.transform.localRotation = Quaternion.identity;
        child.transform.localScale = new Vector3(2, 1, 1);
        var childRenderer = child.AddComponent<MeshRenderer>();
        childRenderer.localBounds = b;
        SampleBounds("hierarchy.matrixOverflow", b, child.transform);
        SampleResult("renderer.world.matrixOverflow", () => childRenderer.bounds);

        root.transform.localScale = Vector3.one;
        child.transform.localScale = Vector3.one;
        Object.DestroyImmediate(root);
        if (child != null) Object.DestroyImmediate(child);

        RecordFit(rows, "overflow", new Vector3(1e20f, 1, 1), new Vector3(1e20f, 1, 1), b);
        RecordFit(rows, "overflowY", new Vector3(1, 1e20f, 1), new Vector3(1, 1e20f, 1), b);
        RecordFit(rows, "localInfinity", Vector3.one, Vector3.one,
            new Bounds(b.center, new Vector3(float.PositiveInfinity, 6, 10)));
        RecordFit(rows, "sizeOverflow", Vector3.one, Vector3.one, huge);
        RecordFit(rows, "nanCenter", Vector3.one, Vector3.one, new Bounds(new Vector3(float.NaN, -3, 5), b.size));
        RecordFit(rows, "regular", new Vector3(2, 3, 4), new Vector3(-0.5f, 2, 4), b);
        RecordFit(rows, "zeroWidth", Vector3.one, new Vector3(0, 1, 1), b);
        rows.Add("{\"k\":\"complete\",\"v\":true}");
        Directory.CreateDirectory(output);
        File.WriteAllLines(Path.Combine(output, "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }

    static string Pair(Vector2 value) =>
        value.x.ToString("R", CultureInfo.InvariantCulture) + "," + value.y.ToString("R", CultureInfo.InvariantCulture);

    static void RecordFit(List<string> rows, string key, Vector3 parentScale, Vector3 childScale, Bounds local)
    {
        var parent = new GameObject("Fitting parent");
        var target = new GameObject("Fitting target");
        target.transform.SetParent(parent.transform, false);
        parent.transform.localScale = parentScale;
        target.transform.localScale = childScale;
        target.AddComponent<MeshRenderer>().localBounds = local;
        try
        {
            RecordCollider<BoxCollider2D>("box", collider => Pair(collider.size) + "|" + Pair(collider.offset));
            RecordCollider<CapsuleCollider2D>("capsule", collider => Pair(collider.size) + "|" + Pair(collider.offset));
            RecordCollider<EdgeCollider2D>("edge", collider => string.Join("|", Array.ConvertAll(collider.points, Pair)));
        }
        finally
        {
            parent.transform.localScale = Vector3.one;
            target.transform.localScale = Vector3.one;
            Object.DestroyImmediate(parent);
        }

        void RecordCollider<T>(string shape, Func<T, string> read) where T : Collider2D
        {
            int invalidResults = 0;
            void OnLog(string message, string stackTrace, LogType type)
            {
                if (type == LogType.Assert && message == "Invalid AABB result") invalidResults++;
            }

            Application.logMessageReceived += OnLog;
            T collider;
            try { collider = target.AddComponent<T>(); }
            finally { Application.logMessageReceived -= OnLog; }

            rows.Add(JsonUtility.ToJson(new TextRow
            {
                k = "fit." + key + "." + shape,
                v = read(collider) + "|" + invalidResults,
            }));
            Object.DestroyImmediate(collider);
        }
    }
}
