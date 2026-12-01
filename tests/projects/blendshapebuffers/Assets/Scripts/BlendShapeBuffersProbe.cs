using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>
/// Measures <see cref="Mesh.GetBlendShapeBuffer(BlendShapeBufferLayout)"/>,
/// <see cref="Mesh.GetBlendShapeBuffer()"/>, <see cref="Mesh.GetBlendShapeBufferRange(int)"/>,
/// <see cref="BlendShapeBufferRange"/>, and <see cref="PlayerSettings.legacyClampBlendShapeWeights"/>.
/// </summary>
public sealed class BlendShapeBuffersProbe : MonoBehaviour
{
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<string> m_Logs = new List<string>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("BlendShapeBuffersProbe").AddComponent<BlendShapeBuffersProbe>();

    void OnLog(string msg, string stack, LogType type) => m_Logs.Add(type + ":" + msg);

    static string Q(string s) => "\"" + (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";
    static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);

    void RecordRaw(string key, string jsonVal) => m_Out.Append("{\"k\":").Append(Q(key)).Append(",\"v\":").Append(jsonVal).Append("}\n");
    void Record(string key, string val) => RecordRaw(key, Q(val));
    void Record(string key, int val) => RecordRaw(key, val.ToString(CultureInfo.InvariantCulture));
    void Record(string key, uint val) => RecordRaw(key, val.ToString(CultureInfo.InvariantCulture));
    void Record(string key, bool val) => RecordRaw(key, val ? "true" : "false");
    void Record(string key, float val) => RecordRaw(key, F(val));

    string DrainLogs()
    {
        var s = string.Join(" | ", m_Logs);
        m_Logs.Clear();
        return s;
    }

    static string HexWords(uint[] words) => string.Join(",", words.Select(w => w.ToString("x8", CultureInfo.InvariantCulture)));

    void RecordBuffer(string prefix, GraphicsBuffer buf)
    {
        Record(prefix + ".null", buf == null);
        if (buf == null) return;
        Record(prefix + ".valid", buf.IsValid());
        Record(prefix + ".count", buf.count);
        Record(prefix + ".stride", buf.stride);
        Record(prefix + ".target", (int)buf.target);
        int wordCount = buf.count * (buf.stride / 4);
        var words = new uint[wordCount];
        buf.GetData(words);
        Record(prefix + ".words", HexWords(words));
    }

    void ProbeCall(string key, Action act)
    {
        m_Logs.Clear();
        string ex = "";
        try { act(); }
        catch (Exception e) { ex = e.GetType().Name + ": " + e.Message; }
        Record(key + ".ex", ex);
        Record(key + ".logs", DrainLogs());
    }

    static Exception RunOnWorker(Action act)
    {
        Exception caught = null;
        var t = new Thread(() =>
        {
            try { act(); }
            catch (Exception e) { caught = e; }
        });
        t.Start();
        t.Join(5000);
        return caught;
    }

    static Mesh MakeBaseMesh(string name)
    {
        var m = new Mesh { name = name };
        m.vertices = new[]
        {
            new Vector3(0f, 0f, 0f),
            new Vector3(1f, 0f, 0f),
            new Vector3(0f, 1f, 0f),
            new Vector3(1f, 1f, 0f),
        };
        m.normals = new[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
        m.tangents = new[] { new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1) };
        m.triangles = new[] { 0, 2, 1, 1, 2, 3 };
        return m;
    }

    static Mesh MakeShapedMesh(string name)
    {
        var m = MakeBaseMesh(name);
        // Shape 0 ("Sparse"): 1 frame at 100. Vertex 0: zero; Vertex 1: pos+norm+tan; Vertex 2: normal only; Vertex 3: tangent only.
        m.AddBlendShapeFrame("Sparse", 100f,
            new[] { Vector3.zero, new Vector3(0.5f, -0.25f, 1.0f), Vector3.zero, Vector3.zero },
            new[] { Vector3.zero, new Vector3(0.125f, 0.25f, -0.5f), new Vector3(0f, 1f, 0f), Vector3.zero },
            new[] { Vector3.zero, new Vector3(-0.5f, 0.75f, 0.25f), Vector3.zero, new Vector3(0f, 0f, 0.5f) });
        // Shape 1 ("Multi"): 2 frames at 25 and 100. Frame 0 touches v0; Frame 1 touches v0 & v3.
        m.AddBlendShapeFrame("Multi", 25f,
            new[] { new Vector3(0.25f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero },
            null, null);
        m.AddBlendShapeFrame("Multi", 100f,
            new[] { new Vector3(1.0f, 0.5f, 0f), Vector3.zero, Vector3.zero, new Vector3(0f, -1.0f, 0.5f) },
            new[] { new Vector3(0f, 0.5f, 0f), Vector3.zero, Vector3.zero, new Vector3(0.25f, 0f, 0f) },
            null);
        // Shape 2 ("ZeroOnly"): 1 frame with all zero deltas.
        m.AddBlendShapeFrame("ZeroOnly", 100f,
            new[] { Vector3.zero, Vector3.zero, Vector3.zero, Vector3.zero },
            null, null);
        // Shape 3 ("Over100"): 1 frame at weight 200 (distinguishes [0, 100] vs [0, lastFrameWeight] clamping).
        m.AddBlendShapeFrame("Over100", 200f,
            new[] { Vector3.zero, Vector3.zero, new Vector3(0f, 0f, 2f), Vector3.zero },
            null, null);
        return m;
    }

    IEnumerator Start()
    {
        // Wait one frame so GPU readback has an active graphics context.
        yield return null;
        Application.logMessageReceived += OnLog;
        var outDir = Environment.GetEnvironmentVariable("BLENDSHAPE_BUFFERS_OUT") ?? "/tmp/blendshapebuffers";
        Directory.CreateDirectory(outDir);

        // 1. Mesh with no blend shapes
        var empty = MakeBaseMesh("EmptyMesh");
        ProbeCall("empty.default", () => { using var b = empty.GetBlendShapeBuffer(); Record("empty.default.null", b == null); });
        ProbeCall("empty.perShape", () => { using var b = empty.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape); Record("empty.perShape.null", b == null); });
        ProbeCall("empty.perVertex", () => { using var b = empty.GetBlendShapeBuffer(BlendShapeBufferLayout.PerVertex); Record("empty.perVertex.null", b == null); });
        ProbeCall("empty.range0", () => { var r = empty.GetBlendShapeBufferRange(0); Record("empty.range0.val", $"{r.startIndex}..{r.endIndex}"); });

        // 2. Mesh with only zero-delta blend shape
        var zeroOnly = MakeBaseMesh("ZeroMesh");
        zeroOnly.AddBlendShapeFrame("AllZero", 100f, new Vector3[4], null, null);
        ProbeCall("zero.perShape", () => { using var b = zeroOnly.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape); RecordBuffer("zero.perShape", b); });
        ProbeCall("zero.perVertex", () => { using var b = zeroOnly.GetBlendShapeBuffer(BlendShapeBufferLayout.PerVertex); RecordBuffer("zero.perVertex", b); });
        ProbeCall("zero.range0", () => { var r = zeroOnly.GetBlendShapeBufferRange(0); Record("zero.range0.val", $"{r.startIndex}..{r.endIndex}"); });

        // 3. Shaped mesh: PerShape, default overload, PerVertex, GetBlendShapeBufferRange (valid + OOB)
        var shaped = MakeShapedMesh("ShapedMesh");
        using (var defBuf = shaped.GetBlendShapeBuffer())
        using (var psBuf = shaped.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape))
        using (var pvBuf = shaped.GetBlendShapeBuffer(BlendShapeBufferLayout.PerVertex))
        {
            RecordBuffer("shaped.default", defBuf);
            RecordBuffer("shaped.perShape", psBuf);
            RecordBuffer("shaped.perVertex", pvBuf);
            Record("shaped.defaultSamePtr", defBuf.GetNativeBufferPtr() == psBuf.GetNativeBufferPtr());
            Record("shaped.distinctWrappers", !ReferenceEquals(defBuf, psBuf));
            Record("shaped.perVertexDifferentPtr", psBuf.GetNativeBufferPtr() != pvBuf.GetNativeBufferPtr());
        }
        // Check ranges for indices -1..5 (4 shapes, 5 total frames)
        for (int idx = -1; idx <= 5; idx++)
        {
            int captured = idx;
            ProbeCall($"shaped.range.{idx}", () =>
            {
                var r = shaped.GetBlendShapeBufferRange(captured);
                Record($"shaped.range.{captured}.val", $"{r.startIndex}..{r.endIndex}");
            });
        }

        // 4. Invalid layout enum value
        ProbeCall("shaped.invalidLayout", () =>
        {
            using var b = shaped.GetBlendShapeBuffer((BlendShapeBufferLayout)99);
            Record("shaped.invalidLayout.null", b == null);
            if (b != null)
            {
                Record("shaped.invalidLayout.stride", b.stride);
                Record("shaped.invalidLayout.count", b.count);
            }
        });

        // 5. Multiple views, independent disposal, mutation (AddBlendShapeFrame / ClearBlendShapes)
        var mut = MakeShapedMesh("MutMesh");
        var v1 = mut.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape);
        var v2 = mut.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape);
        IntPtr ptrBefore = v1.GetNativeBufferPtr();
        v1.Dispose();
        Record("mut.afterDisposeOne.v1Valid", v1.IsValid());
        Record("mut.afterDisposeOne.v2Valid", v2.IsValid());
        mut.AddBlendShapeFrame("Added", 100f, new[] { new Vector3(0, 0, 2f), Vector3.zero, Vector3.zero, Vector3.zero }, null, null);
        Record("mut.afterAdd.oldValid", v2.IsValid());
        using (var v3 = mut.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape))
        {
            Record("mut.afterAdd.newSamePtr", v3.GetNativeBufferPtr() == ptrBefore);
            Record("mut.afterAdd.count", v3.count);
        }
        v2.Dispose();
        var vBeforeClear = mut.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape);
        mut.ClearBlendShapes();
        Record("mut.afterClear.oldValid", vBeforeClear.IsValid());
        vBeforeClear.Dispose();
        ProbeCall("mut.afterClear.get", () => { using var b = mut.GetBlendShapeBuffer(); Record("mut.afterClear.get.null", b == null); });

        // 6. Non-readable mesh still provides blend shape buffers
        var nonRead = MakeShapedMesh("NonReadMesh");
        nonRead.UploadMeshData(true);
        Record("nonRead.isReadable", nonRead.isReadable);
        ProbeCall("nonRead.perShape", () => { using var b = nonRead.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape); Record("nonRead.perShape.count", b != null ? b.count : -1); });
        ProbeCall("nonRead.perVertex", () => { using var b = nonRead.GetBlendShapeBuffer(BlendShapeBufferLayout.PerVertex); Record("nonRead.perVertex.count", b != null ? b.count : -1); });

        // 7. Off-main-thread checks
        var wBuf = RunOnWorker(() => shaped.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape));
        Record("worker.getBuffer", wBuf != null ? wBuf.GetType().Name + ": " + wBuf.Message : "none");
        var wRange = RunOnWorker(() => shaped.GetBlendShapeBufferRange(0));
        Record("worker.getRange", wRange != null ? wRange.GetType().Name + ": " + wRange.Message : "none");

        // 7b. Small-delta sparsity threshold controls (-0.0f, 1e-7f..1e-4f, diagonal, split pos+norm, normal/tangent)
        var small = MakeBaseMesh("SmallDeltaMesh");
        small.AddBlendShapeFrame("NegZero", 100f, new[] { new Vector3(-0.0f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null, null);
        small.AddBlendShapeFrame("E7", 100f, new[] { new Vector3(1e-7f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null, null);
        small.AddBlendShapeFrame("E6", 100f, new[] { new Vector3(1e-6f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null, null);
        small.AddBlendShapeFrame("E5", 100f, new[] { new Vector3(1e-5f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null, null);
        small.AddBlendShapeFrame("E5_11", 100f, new[] { new Vector3(1.1e-5f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null, null);
        small.AddBlendShapeFrame("E5_50", 100f, new[] { new Vector3(5e-5f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null, null);
        small.AddBlendShapeFrame("E4", 100f, new[] { new Vector3(1e-4f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null, null);
        small.AddBlendShapeFrame("Diag", 100f, new[] { new Vector3(7.5e-6f, 7.5e-6f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null, null);
        small.AddBlendShapeFrame("SplitPN", 100f, new[] { new Vector3(8e-6f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, new[] { new Vector3(8e-6f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null);
        small.AddBlendShapeFrame("NormE6", 100f, new Vector3[4], new[] { new Vector3(1e-6f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null);
        small.AddBlendShapeFrame("NormE5", 100f, new Vector3[4], new[] { new Vector3(1e-5f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null);
        small.AddBlendShapeFrame("NormE5_11", 100f, new Vector3[4], new[] { new Vector3(1.1e-5f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null);
        small.AddBlendShapeFrame("NormE4", 100f, new Vector3[4], new[] { new Vector3(1e-4f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null);
        small.AddBlendShapeFrame("TanE6", 100f, new Vector3[4], null, new[] { new Vector3(1e-6f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero });
        small.AddBlendShapeFrame("TanE5", 100f, new Vector3[4], null, new[] { new Vector3(1e-5f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero });
        small.AddBlendShapeFrame("TanE5_11", 100f, new Vector3[4], null, new[] { new Vector3(1.1e-5f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero });
        small.AddBlendShapeFrame("TanE4", 100f, new Vector3[4], null, new[] { new Vector3(1e-4f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero });
        using (var sb = small.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape))
        {
            Record("small.perShape.count", sb != null ? sb.count : -1);
        }
        for (int idx = 0; idx < 17; idx++)
        {
            var r = small.GetBlendShapeBufferRange(idx);
            Record($"small.range.{idx}.val", $"{r.startIndex}..{r.endIndex}");
        }
        DestroyImmediate(small);

        // 8. PlayerSettings.legacyClampBlendShapeWeights
        bool origClamp = PlayerSettings.legacyClampBlendShapeWeights;
        Record("clamp.initial", origClamp);
        var smrGo = new GameObject("ClampTest");
        var smr = smrGo.AddComponent<SkinnedMeshRenderer>();
        smr.sharedMesh = shaped;
        var clampEdge = MakeBaseMesh("ClampEdgeMesh");
        clampEdge.AddBlendShapeFrame("NegOnly", -50f, new[] { new Vector3(2f, 0f, 0f), Vector3.zero, Vector3.zero, Vector3.zero }, null, null);
        // Non-collinear deltas (-2 at -50, +6 at +100) distinguish direct linear interpolation from zero-rest-pose interpolation.
        clampEdge.AddBlendShapeFrame("NegPos", -50f, new[] { Vector3.zero, new Vector3(-2f, 0f, 0f), Vector3.zero, Vector3.zero }, null, null);
        clampEdge.AddBlendShapeFrame("NegPos", 100f, new[] { Vector3.zero, new Vector3(6f, 0f, 0f), Vector3.zero, Vector3.zero }, null, null);
        clampEdge.AddBlendShapeFrame("Sub100", 50f, new[] { Vector3.zero, Vector3.zero, new Vector3(2f, 0f, 0f), Vector3.zero }, null, null);
        try
        {
            foreach (bool clamp in new[] { false, true })
            {
                PlayerSettings.legacyClampBlendShapeWeights = clamp;
                // Wait one frame for the updated PlayerSettings clamp setting to take effect.
                yield return null;
                string tag = clamp ? "clamp.on" : "clamp.off";
                Record(tag + ".prop", PlayerSettings.legacyClampBlendShapeWeights);
                smr.sharedMesh = shaped;
                foreach (float w in new[] { -50f, 50f, 150f, 250f })
                {
                    string ws = ((int)w).ToString(CultureInfo.InvariantCulture);
                    smr.SetBlendShapeWeight(0, w);
                    smr.SetBlendShapeWeight(1, w);
                    smr.SetBlendShapeWeight(3, w);
                    Record($"{tag}.w{ws}.get0", smr.GetBlendShapeWeight(0));
                    Record($"{tag}.w{ws}.get1", smr.GetBlendShapeWeight(1));
                    Record($"{tag}.w{ws}.get3", smr.GetBlendShapeWeight(3));
                    var baked = new Mesh();
                    smr.BakeMesh(baked);
                    var bv = baked.vertices;
                    Record($"{tag}.w{ws}.v0x", bv[0].x);
                    Record($"{tag}.w{ws}.v1x", bv[1].x);
                    Record($"{tag}.w{ws}.v2z", bv[2].z);
                    Record($"{tag}.w{ws}.v3y", bv[3].y);
                    DestroyImmediate(baked);
                }

                // Negative-frame-weight & sub-100 frame-weight clamping controls
                string edgeTag = clamp ? "clampEdge.on" : "clampEdge.off";
                smr.sharedMesh = clampEdge;
                foreach (float w in new[] { -100f, -50f, -25f, 0f, 25f, 50f, 75f, 150f })
                {
                    string ws = ((int)w).ToString(CultureInfo.InvariantCulture);
                    smr.SetBlendShapeWeight(0, w);
                    smr.SetBlendShapeWeight(1, w);
                    smr.SetBlendShapeWeight(2, w);
                    var baked = new Mesh();
                    smr.BakeMesh(baked);
                    var bv = baked.vertices;
                    Record($"{edgeTag}.w{ws}.v0x", bv[0].x);
                    Record($"{edgeTag}.w{ws}.v1x", bv[1].x);
                    Record($"{edgeTag}.w{ws}.v2x", bv[2].x);
                    DestroyImmediate(baked);
                }
            }
        }
        finally
        {
            PlayerSettings.legacyClampBlendShapeWeights = origClamp;
            DestroyImmediate(smrGo);
            DestroyImmediate(clampEdge);
        }

        DestroyImmediate(empty);
        DestroyImmediate(zeroOnly);
        DestroyImmediate(shaped);
        DestroyImmediate(mut);
        DestroyImmediate(nonRead);

        Application.logMessageReceived -= OnLog;
        Record("complete", true);
        File.WriteAllText(Path.Combine(outDir, "values.jsonl"), m_Out.ToString());
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}
