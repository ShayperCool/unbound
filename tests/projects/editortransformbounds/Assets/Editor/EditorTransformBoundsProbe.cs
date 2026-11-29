using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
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
        RecordFit(rows, "regular", new Vector3(2, 4, 8), new Vector3(-0.5f, 2, 4), b);
        RecordFit(rows, "zeroWidth", Vector3.one, new Vector3(0, 1, 1), b);
        var skinOwner = new GameObject("Skin owner");
        var parentBone = new GameObject("Skin root parent");
        var bone = new GameObject("Skin root");
        bone.transform.SetParent(parentBone.transform, false);
        var skin = skinOwner.AddComponent<SkinnedMeshRenderer>();
        skin.rootBone = bone.transform;
        parentBone.transform.localScale = new Vector3(float.MaxValue, 1, 1);
        bone.transform.localScale = new Vector3(2, 1, 1);
        skin.localBounds = b;
        SampleResult("skin.world.authored", () => skin.bounds);
        skin.enabled = false;
        skin.localBounds = b;
        SampleResult("skin.world.disabled", () => skin.bounds);
        skin.enabled = true;
        skin.updateWhenOffscreen = true;
        skin.localBounds = b;
        SampleResult("skin.world.offscreen", () => skin.bounds);
        Object.DestroyImmediate(skinOwner);
        parentBone.transform.localScale = Vector3.one;
        bone.transform.localScale = Vector3.one;
        Object.DestroyImmediate(parentBone);

        RecordProjectionCases(rows, b);
        RecordPolygonPhysics(rows, b);
        rows.Add("{\"k\":\"complete\",\"v\":true}");
        Directory.CreateDirectory(output);
        File.WriteAllLines(Path.Combine(output, "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }

    static void RecordPolygonPhysics(List<string> rows, Bounds local)
    {
        var pathRows = new List<string>();
        var owner = new GameObject("Polygon physics");
        var parent = new GameObject("Polygon scale parent");
        owner.transform.SetParent(parent.transform, false);
        try
        {
            var renderer = owner.AddComponent<MeshRenderer>();
            renderer.localBounds = new Bounds(new Vector3(2, -3, float.PositiveInfinity), local.size);
            var polygon = owner.AddComponent<PolygonCollider2D>();
            Record("polygon.physics.invalidFit");
            Object.DestroyImmediate(polygon);

            renderer.localBounds = local;
            parent.transform.localScale = owner.transform.localScale = new Vector3(1, 1e20f, 1);
            polygon = owner.AddComponent<PolygonCollider2D>();
            Record("polygon.physics.overflowY");
            Object.DestroyImmediate(polygon);
            parent.transform.localScale = owner.transform.localScale = Vector3.one;

            renderer.localBounds = new Bounds(new Vector3(2, -3, float.PositiveInfinity), local.size);
            polygon = owner.AddComponent<PolygonCollider2D>();
            var triangle = new[] { Vector2.zero, Vector2.right, Vector2.up };
            polygon.points = triangle;
            Record("polygon.physics.replacement");
            var coincident = Enumerable.Repeat(new Vector2(2, 3), 5).ToArray();
            polygon.points = coincident;
            Record("polygon.physics.coincident");
            polygon.offset = Vector2.one;
            owner.transform.localScale = new Vector3(2, 3, 1);
            Record("polygon.physics.coincidentRebuild");
            polygon.offset = Vector2.zero;
            owner.transform.localScale = Vector3.one;

            polygon.pathCount = 2;
            polygon.SetPath(0, triangle);
            polygon.SetPath(1, coincident);
            Record("polygon.physics.mixed");
            RecordPaths("polygon.paths.mixed");
            polygon.SetPath(0, new Vector2[3]);
            Record("polygon.physics.allCoincident");
            RecordPaths("polygon.paths.allCoincident");
            polygon.pathCount = 1;
            polygon.points = new[] { Vector2.zero, Vector2.right };
            Record("polygon.physics.two");
            polygon.pathCount = 0;
            Record("polygon.physics.noPaths");

            polygon.pathCount = 2;
            polygon.SetPath(0, coincident);
            RecordPaths("polygon.paths.coincidentThenEmpty");
            polygon.pathCount = 0;
            polygon.pathCount = 2;
            polygon.SetPath(1, coincident);
            RecordPaths("polygon.paths.emptyThenCoincident");
            var edge = new[] { Vector2.zero, Vector2.right };
            polygon.SetPath(0, edge);
            RecordPaths("polygon.paths.shortThenCoincident");
            polygon.SetPath(0, coincident);
            polygon.SetPath(1, edge);
            RecordPaths("polygon.paths.coincidentThenShort");

            rows.AddRange(pathRows);

            void Record(string key) => rows.Add(JsonUtility.ToJson(new TextRow
                { k = key, v = WithState(Points(polygon.points)) }));

            void RecordPaths(string key)
            {
                var paths = Enumerable.Range(0, polygon.pathCount).Select(i => Points(polygon.GetPath(i)));
                pathRows.Add(JsonUtility.ToJson(new TextRow { k = key,
                    v = WithState(polygon.pathCount + "|" + string.Join("/", paths)) }));
            }

            string WithState(string value) => value + "|" + polygon.shapeCount + "|" + polygon.errorState;

            static string Points(Vector2[] points) => string.Join(";", points.Select(point =>
                point.x.ToString("R", CultureInfo.InvariantCulture) + "," +
                point.y.ToString("R", CultureInfo.InvariantCulture)));
        }
        finally
        {
            parent.transform.localScale = owner.transform.localScale = Vector3.one;
            Object.DestroyImmediate(parent);
        }
    }

    static void RecordProjectionCases(List<string> rows, Bounds local)
    {
        var previousHandler = Debug.unityLogger.logHandler;
        var handler = new ProjectionLogHandler(previousHandler);
        var previousTrace = Application.GetStackTraceLogType(LogType.Assert);
        var messages = new List<string>();
        void Observe(string message, string trace, LogType type)
        {
            if (message == "Invalid AABB result")
                messages.Add(type + ":" + (string.IsNullOrEmpty(trace) ? "empty" : "nonempty"));
        }

        Debug.unityLogger.logHandler = handler;
        Application.logMessageReceived += Observe;
        try
        {
            var x = new Vector3(1e20f, 1, 1);
            Record<BoxCollider2D>("route.boxX", x, local);
            Record<CapsuleCollider2D>("route.capsuleX", x, local);
            Record<EdgeCollider2D>("route.edgeX", x, local);
            Record<CircleCollider2D>("route.circleX", x, local);
            Record<PolygonCollider2D>("polygon.overflowX", x, local);
            Record<PolygonCollider2D>("polygon.overflowY", new Vector3(1, 1e20f, 1), local);
            Record<PolygonCollider2D>("polygon.overflowZ", new Vector3(1, 1, 1e20f), local);
            Record<PolygonCollider2D>("polygon.finite", Vector3.one, local);
            Record<PolygonCollider2D>("polygon.xyZero", Vector3.one, new Bounds(local.center, new Vector3(0, 0, 10)));
            Record<PolygonCollider2D>("polygon.centerNaN", Vector3.one,
                new Bounds(new Vector3(float.NaN, -3, 5), local.size));
            var infiniteExtent = new Bounds(local.center, new Vector3(float.PositiveInfinity, 6, 10));
            Record<PolygonCollider2D>("polygon.extentInf", Vector3.one, infiniteExtent);
            Record<PolygonCollider2D>("polygon.depthInf", Vector3.one,
                new Bounds(local.center, new Vector3(4, 6, float.PositiveInfinity)));
            Record<PolygonCollider2D>("polygon.extentNaN", Vector3.one,
                new Bounds(local.center, new Vector3(float.NaN, 6, 10)));
            Record<PolygonCollider2D>("polygon.scriptTrace", Vector3.one, infiniteExtent, StackTraceLogType.ScriptOnly);
            Record<PolygonCollider2D>("polygon.fullTrace", Vector3.one, infiniteExtent, StackTraceLogType.Full);
        }
        finally
        {
            Application.logMessageReceived -= Observe;
            Debug.unityLogger.logHandler = previousHandler;
            Application.SetStackTraceLogType(LogType.Assert, previousTrace);
        }

        void Record<T>(string key, Vector3 scale, Bounds bounds, StackTraceLogType trace = StackTraceLogType.None)
            where T : Collider2D
        {
            var parent = new GameObject("Projection parent");
            var child = new GameObject("Projection child");
            child.transform.SetParent(parent.transform, false);
            parent.transform.localScale = child.transform.localScale = scale;
            child.AddComponent<MeshRenderer>().localBounds = bounds;
            try
            {
                messages.Clear();
                handler.Count = 0;
                Application.SetStackTraceLogType(LogType.Assert, trace);
                var collider = child.AddComponent<T>();
                string observed = handler.Count + "|" + string.Join(",", messages);
                if (collider is PolygonCollider2D polygon)
                    observed += "|" + string.Join(";", polygon.points.Select(point =>
                        point.x.ToString("R", CultureInfo.InvariantCulture) + "," +
                        point.y.ToString("R", CultureInfo.InvariantCulture)));
                rows.Add(JsonUtility.ToJson(new TextRow { k = key, v = observed }));
            }
            finally
            {
                parent.transform.localScale = child.transform.localScale = Vector3.one;
                Object.DestroyImmediate(parent);
            }
        }
    }

    sealed class ProjectionLogHandler : ILogHandler
    {
        readonly ILogHandler m_Original;
        internal int Count;

        internal ProjectionLogHandler(ILogHandler original) => m_Original = original;
        public void LogException(Exception exception, Object context) => m_Original.LogException(exception, context);
        public void LogFormat(LogType type, Object context, string format, params object[] args)
        {
            if (string.Format(CultureInfo.InvariantCulture, format, args) == "Invalid AABB result") Count++;
            m_Original.LogFormat(type, context, format, args);
        }
    }

    static float[] SizeAndOffset(Vector2 size, Vector2 offset) => new[] { size.x, size.y, offset.x, offset.y };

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
            RecordCollider<BoxCollider2D>("box", collider => SizeAndOffset(collider.size, collider.offset));
            RecordCollider<CapsuleCollider2D>("capsule", collider => SizeAndOffset(collider.size, collider.offset));
            RecordCollider<EdgeCollider2D>("edge", collider => collider.points.SelectMany(point => new[] { point.x, point.y }));
        }
        finally
        {
            parent.transform.localScale = Vector3.one;
            target.transform.localScale = Vector3.one;
            Object.DestroyImmediate(parent);
        }

        void RecordCollider<T>(string shape, Func<T, IEnumerable<float>> read) where T : Collider2D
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

            rows.Add(JsonUtility.ToJson(new NumberRow
            {
                k = "fit." + key + "." + shape,
                v = read(collider).Append(invalidResults).ToArray(),
            }));
            Object.DestroyImmediate(collider);
        }
    }
}
