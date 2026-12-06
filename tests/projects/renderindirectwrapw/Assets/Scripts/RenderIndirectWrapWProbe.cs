using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.UIElements;

public class UitkProbe : MonoBehaviour
{
    public UIDocument document;
    public Texture2D picture;

    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<string> m_Logs = new List<string>();
    bool m_CaptureWarnings;
    readonly List<UnityEngine.Object> m_Owned = new List<UnityEngine.Object>();
    readonly List<IDisposable> m_Disposables = new List<IDisposable>();

    T Own<T>(T obj) where T : UnityEngine.Object { m_Owned.Add(obj); return obj; }
    T Disp<T>(T obj) where T : IDisposable { m_Disposables.Add(obj); return obj; }

    IEnumerator Start()
    {
        var outDir = Environment.GetEnvironmentVariable("RENDER_INDIRECT_WRAPW_OUT");
        if (string.IsNullOrEmpty(outDir)) outDir = Path.Combine(Application.temporaryCachePath, "renderindirectwrapw");
        Directory.CreateDirectory(outDir);
        var outPath = Path.Combine(outDir, "values.jsonl");

        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type == LogType.Error || type == LogType.Exception || type == LogType.Assert
                || (m_CaptureWarnings && type == LogType.Warning))
                m_Logs.Add(type + ":" + cond);
        };
        Application.logMessageReceived += onLog;

        bool finished = false;
        try
        {
            Record("device.type", SystemInfo.graphicsDeviceType.ToString());
            RecordArgsLayouts();

            var rmp = RunRenderMeshPrimitives();
            while (rmp.MoveNext()) yield return rmp.Current;

            var indirect = RunIndirectDraws();
            while (indirect.MoveNext()) yield return indirect.Current;

            RunWrapModeW();

            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            finished = true;
        }
        finally
        {
            Application.logMessageReceived -= onLog;
            foreach (var d in m_Disposables) { try { d.Dispose(); } catch { } }
            foreach (var o in m_Owned) { if (o != null) DestroyImmediate(o); }
            if (!finished) Record("aborted", "true");
            File.WriteAllText(outPath, m_Out.ToString());
#if UNITY_EDITOR
            UnityEditor.EditorApplication.Exit(0);
#else
            Application.Quit(0);
#endif
        }
    }

    void Record(string key, string value)
    {
        m_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(value)).Append("}\n");
    }

    static string JsonStr(string s) =>
        "\"" + (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";

    void TryCall(string key, Action action)
    {
        m_Logs.Clear();
        m_CaptureWarnings = true;
        string ex = "ok";
        try { action(); }
        catch (ArgumentException ae) { ex = ae.GetType().Name + ":" + (ae.ParamName ?? ""); }
        catch (Exception e) { ex = e.GetType().Name; }
        finally { m_CaptureWarnings = false; }
        Record(key + ".call", ex);
        if (m_Logs.Count > 0) Record(key + ".log", string.Join(" | ", m_Logs));
    }

    static string ReadGrid(RenderTexture rt, Texture2D cpu)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        cpu.ReadPixels(new Rect(0, 0, rt.width, rt.height), 0, 0);
        cpu.Apply(false, false);
        RenderTexture.active = prev;
        var px = cpu.GetPixels32();
        var sb = new StringBuilder();
        for (int y = 0; y < rt.height; y++)
        {
            for (int x = 0; x < rt.width; x++)
            {
                var c = px[y * rt.width + x];
                if (c.r == 0 && c.g == 0 && c.b == 0 && c.a == 0) continue;
                if (sb.Length > 0) sb.Append(';');
                sb.Append(x).Append(',').Append(y).Append(':')
                  .Append(c.r).Append(',').Append(c.g).Append(',').Append(c.b).Append(',').Append(c.a);
            }
        }
        return sb.Length == 0 ? "empty" : sb.ToString();
    }

    static string ReadFloat4(RenderTexture rt, Texture2D cpu)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        cpu.ReadPixels(new Rect(0, 0, 1, 1), 0, 0);
        cpu.Apply(false, false);
        RenderTexture.active = prev;
        var c = cpu.GetPixel(0, 0);
        return string.Format(Inv, "{0:F4},{1:F4},{2:F4},{3:F4}", c.r, c.g, c.b, c.a);
    }

    Camera MakeGridCamera(string name, RenderTexture rt, Vector3 pos)
    {
        var go = Own(new GameObject(name));
        go.transform.position = pos;
        go.transform.rotation = Quaternion.identity;
        var cam = go.AddComponent<Camera>();
        cam.enabled = false;
        cam.orthographic = true;
        cam.orthographicSize = 4f;
        cam.aspect = 1f;
        cam.nearClipPlane = 0.5f;
        cam.farClipPlane = 30f;
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = Color.clear;
        cam.targetTexture = rt;
        cam.allowHDR = false;
        cam.allowMSAA = false;
        return cam;
    }

    Mesh MakeTwoSubmeshQuad()
    {
        var mesh = Own(new Mesh { name = "TwoSubmeshQuad" });
        // Vertices 0..3: submesh 0 quad at [0,1]x[0,1], red=40/255
        // Vertices 4..7: submesh 1 quad at [0,1]x[1,2], red=120/255 (addressed with baseVertex=4)
        mesh.vertices = new[]
        {
            new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), new Vector3(1f, 1f, 0f), new Vector3(0f, 1f, 0f),
            new Vector3(0f, 1f, 0f), new Vector3(1f, 1f, 0f), new Vector3(1f, 2f, 0f), new Vector3(0f, 2f, 0f),
        };
        mesh.colors32 = new[]
        {
            new Color32(40, 0, 0, 255), new Color32(40, 0, 0, 255), new Color32(40, 0, 0, 255), new Color32(40, 0, 0, 255),
            new Color32(120, 0, 0, 255), new Color32(120, 0, 0, 255), new Color32(120, 0, 0, 255), new Color32(120, 0, 0, 255),
        };
        mesh.subMeshCount = 2;
        mesh.SetIndices(new[] { 0, 1, 2, 0, 2, 3 }, MeshTopology.Triangles, 0, false, 0);
        mesh.SetIndices(new[] { 0, 1, 2, 0, 2, 3 }, MeshTopology.Triangles, 1, false, 4);
        mesh.RecalculateBounds();
        return mesh;
    }

    // =========================================================================
    // Section 0: IndirectDrawArgs / IndirectDrawIndexedArgs struct layouts
    // =========================================================================

    void RecordArgsLayouts()
    {
        Record("args.nonindexed.const_size", GraphicsBuffer.IndirectDrawArgs.size.ToString(Inv));
        Record("args.nonindexed.marshal_size", Marshal.SizeOf<GraphicsBuffer.IndirectDrawArgs>().ToString(Inv));
        Record("args.indexed.const_size", GraphicsBuffer.IndirectDrawIndexedArgs.size.ToString(Inv));
        Record("args.indexed.marshal_size", Marshal.SizeOf<GraphicsBuffer.IndirectDrawIndexedArgs>().ToString(Inv));

        var bNon = Disp(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments | GraphicsBuffer.Target.Structured, 1, GraphicsBuffer.IndirectDrawArgs.size));
        bNon.SetData(new[]
        {
            new GraphicsBuffer.IndirectDrawArgs
            {
                vertexCountPerInstance = 11,
                instanceCount = 22,
                startVertex = 33,
                startInstance = 44,
            }
        });
        var rawNon = new uint[4];
        bNon.GetData(rawNon);
        Record("args.nonindexed.words", string.Join(",", rawNon));

        var bIdx = Disp(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments | GraphicsBuffer.Target.Structured, 1, GraphicsBuffer.IndirectDrawIndexedArgs.size));
        bIdx.SetData(new[]
        {
            new GraphicsBuffer.IndirectDrawIndexedArgs
            {
                indexCountPerInstance = 11,
                instanceCount = 22,
                startIndex = 33,
                baseVertexIndex = 44,
                startInstance = 55,
            }
        });
        var rawIdx = new uint[5];
        bIdx.GetData(rawIdx);
        Record("args.indexed.words", string.Join(",", rawIdx));
    }

    // =========================================================================
    // Section 1: Graphics.RenderMeshPrimitives
    // =========================================================================

    IEnumerator RunRenderMeshPrimitives()
    {
        var rt = Own(new RenderTexture(8, 8, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear));
        rt.Create();
        var cpu = Own(new Texture2D(8, 8, TextureFormat.RGBA32, false, true));
        var cam = MakeGridCamera("RmpCam", rt, new Vector3(4f, 4f, -10f));
        var otherCam = MakeGridCamera("RmpOtherCam", rt, new Vector3(4f, 4f, -10f));
        var farCam = MakeGridCamera("RmpFarCam", rt, new Vector3(50f, 50f, -10f));

        var mat = Own(new Material(Shader.Find("Probe/RenderIndirectWrapW/MeshPrimitives")));
        mat.SetFloat("_Tag", 50f);
        mat.SetFloat("_Mode", 0f);
        var o2wMat = Own(new Material(Shader.Find("Probe/RenderIndirectWrapW/MeshPrimitives")));
        o2wMat.SetFloat("_Mode", 1f);

        var mesh2 = MakeTwoSubmeshQuad();
        var emptyMesh = Own(new Mesh { name = "EmptyMesh" });
        // Mesh whose own bounds are at (50, 50, 0) in front of farCam, to distinguish default worldBounds from mesh bounds.
        var farMesh = Own(new Mesh { name = "FarMesh" });
        farMesh.vertices = new[]
        {
            new Vector3(50f, 50f, 0f), new Vector3(51f, 50f, 0f), new Vector3(51f, 51f, 0f), new Vector3(50f, 51f, 0f),
        };
        farMesh.colors32 = new[]
        {
            new Color32(40, 0, 0, 255), new Color32(40, 0, 0, 255), new Color32(40, 0, 0, 255), new Color32(40, 0, 0, 255),
        };
        farMesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        farMesh.RecalculateBounds();
        var bigBounds = new Bounds(new Vector3(4f, 4f, 0f), new Vector3(20f, 20f, 20f));

        var cases = new List<(string key, Camera renderCam, Action draw)>();
        void Add(string key, Action draw, Camera renderCam = null) => cases.Add(("rmp." + key, renderCam ?? cam, draw));

        RenderParams Rp(Material m = null) => new RenderParams(m ?? mat) { camera = cam, worldBounds = bigBounds };

        Add("basic", () => Graphics.RenderMeshPrimitives(Rp(), mesh2, 0, 3));
        Add("submesh1", () => Graphics.RenderMeshPrimitives(Rp(), mesh2, 1, 2));
        Add("submesh.neg", () => Graphics.RenderMeshPrimitives(Rp(), mesh2, -1, 1));
        Add("submesh.oob", () => Graphics.RenderMeshPrimitives(Rp(), mesh2, 99, 1));
        Add("inst.zero", () => Graphics.RenderMeshPrimitives(Rp(), mesh2, 0, 0));
        Add("worldbounds.center", () =>
        {
            var rp = new RenderParams(o2wMat) { camera = cam, worldBounds = new Bounds(new Vector3(3f, 5f, 7f), new Vector3(20f, 20f, 20f)) };
            Graphics.RenderMeshPrimitives(rp, mesh2, 0, 1);
        });
        Add("worldbounds.cull.in", () =>
        {
            var rp = new RenderParams(mat) { camera = cam, worldBounds = new Bounds(new Vector3(4f, 4f, 0f), new Vector3(1f, 1f, 1f)) };
            Graphics.RenderMeshPrimitives(rp, mesh2, 0, 1);
        });
        Add("worldbounds.cull.out", () =>
        {
            var rp = new RenderParams(mat) { camera = cam, worldBounds = new Bounds(new Vector3(100f, 100f, 0f), new Vector3(1f, 1f, 1f)) };
            Graphics.RenderMeshPrimitives(rp, mesh2, 0, 1);
        });
        Add("worldbounds.default.origin", () =>
        {
            var rp = new RenderParams(mat) { camera = cam };
            Graphics.RenderMeshPrimitives(rp, mesh2, 0, 1);
        });
        Add("worldbounds.default.far", () =>
        {
            var rp = new RenderParams(mat) { camera = farCam };
            Graphics.RenderMeshPrimitives(rp, farMesh, 0, 1);
        }, farCam);
        Add("matprops.snapshot", () =>
        {
            var mpb = new MaterialPropertyBlock();
            mpb.SetFloat("_Tag", 90f);
            var rp = Rp();
            rp.matProps = mpb;
            Graphics.RenderMeshPrimitives(rp, mesh2, 0, 1);
            mpb.SetFloat("_Tag", 200f);
        });
        Add("layer.match", () =>
        {
            cam.cullingMask = 1 << 5;
            var rp = Rp();
            rp.layer = 5;
            Graphics.RenderMeshPrimitives(rp, mesh2, 0, 1);
        });
        Add("layer.miss", () =>
        {
            cam.cullingMask = 1 << 4;
            var rp = Rp();
            rp.layer = 5;
            Graphics.RenderMeshPrimitives(rp, mesh2, 0, 1);
        });
        Add("layer.oob", () =>
        {
            cam.cullingMask = 1 << 0;
            var rp = Rp();
            rp.layer = 33;
            Graphics.RenderMeshPrimitives(rp, mesh2, 0, 1);
        });
        Add("camera.other", () =>
        {
            var rp = new RenderParams(mat) { camera = otherCam, worldBounds = bigBounds };
            Graphics.RenderMeshPrimitives(rp, mesh2, 0, 1);
        });
        Add("empty.mesh", () => Graphics.RenderMeshPrimitives(Rp(), emptyMesh, 0, 2));
        Add("arg.mesh.null", () => Graphics.RenderMeshPrimitives(Rp(), null, 0, 1));
        Add("arg.material.null", () => Graphics.RenderMeshPrimitives(new RenderParams(null) { camera = cam, worldBounds = bigBounds }, mesh2, 0, 1));

        foreach (var c in cases)
        {
            cam.cullingMask = -1;
            farCam.cullingMask = -1;
            TryCall(c.key, c.draw);
            m_Logs.Clear();
            c.renderCam.Render();
            if (m_Logs.Count > 0) Record(c.key + ".renderlog", string.Join(" | ", m_Logs));
            Record(c.key + ".px", ReadGrid(rt, cpu));
            yield return null;
        }
    }

    // =========================================================================
    // Section 2: Indirect draws (RenderPrimitivesIndirect, RenderPrimitivesIndexedIndirect, RenderMeshIndirect)
    // =========================================================================

    IEnumerator RunIndirectDraws()
    {
        var rt = Own(new RenderTexture(8, 8, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear));
        rt.Create();
        var cpu = Own(new Texture2D(8, 8, TextureFormat.RGBA32, false, true));
        var cam = MakeGridCamera("IndCam", rt, new Vector3(4f, 4f, -10f));
        var bigBounds = new Bounds(new Vector3(4f, 4f, 0f), new Vector3(20f, 20f, 20f));

        var matNonIdx = Own(new Material(Shader.Find("Probe/RenderIndirectWrapW/IndirectNonIndexed")));
        var matIdx = Own(new Material(Shader.Find("Probe/RenderIndirectWrapW/IndirectIndexed")));
        var matMesh = Own(new Material(Shader.Find("Probe/RenderIndirectWrapW/IndirectMesh")));

        // Procedural indexed vertex buffer: 4 groups (group 0..3) at offsets 0, 4, 8, 12
        var verts = new Vector4[16];
        for (int g = 0; g < 4; g++)
        {
            verts[g * 4 + 0] = new Vector4(0f, 0f, g, 0f);
            verts[g * 4 + 1] = new Vector4(1f, 0f, g, 0f);
            verts[g * 4 + 2] = new Vector4(1f, 1f, g, 0f);
            verts[g * 4 + 3] = new Vector4(0f, 1f, g, 0f);
        }
        var vertBuf = Disp(new GraphicsBuffer(GraphicsBuffer.Target.Structured, verts.Length, 16));
        vertBuf.SetData(verts);
        matIdx.SetBuffer("_Verts", vertBuf);

        // Index buffer: 12 indices (0..5 reference vertices 0..3; 6..11 reference vertices 4..7)
        var idx16 = Disp(new GraphicsBuffer(GraphicsBuffer.Target.Index, 12, 2));
        idx16.SetData(new ushort[] { 0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7 });

        // Non-indexed indirect args: 3 commands
        var nonIdxArgs = Disp(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 3, GraphicsBuffer.IndirectDrawArgs.size));
        nonIdxArgs.SetData(new[]
        {
            new GraphicsBuffer.IndirectDrawArgs { vertexCountPerInstance = 6, instanceCount = 2, startVertex = 12, startInstance = 3 },
            new GraphicsBuffer.IndirectDrawArgs { vertexCountPerInstance = 6, instanceCount = 0, startVertex = 18, startInstance = 4 },
            new GraphicsBuffer.IndirectDrawArgs { vertexCountPerInstance = 6, instanceCount = 1, startVertex = 24, startInstance = 5 },
        });

        // Procedural indexed indirect args: 3 commands
        var procIdxArgs = Disp(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 3, GraphicsBuffer.IndirectDrawIndexedArgs.size));
        procIdxArgs.SetData(new[]
        {
            new GraphicsBuffer.IndirectDrawIndexedArgs { indexCountPerInstance = 6, instanceCount = 1, startIndex = 0, baseVertexIndex = 0, startInstance = 2 },
            new GraphicsBuffer.IndirectDrawIndexedArgs { indexCountPerInstance = 6, instanceCount = 2, startIndex = 6, baseVertexIndex = 4, startInstance = 3 },
            new GraphicsBuffer.IndirectDrawIndexedArgs { indexCountPerInstance = 6, instanceCount = 1, startIndex = 0, baseVertexIndex = 12, startInstance = 4 },
        });

        // Multi-submesh mesh for RenderMeshIndirect
        var mesh2 = MakeTwoSubmeshQuad();
        var meshArgs = Disp(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 3, GraphicsBuffer.IndirectDrawIndexedArgs.size));
        meshArgs.SetData(new[]
        {
            new GraphicsBuffer.IndirectDrawIndexedArgs
            {
                indexCountPerInstance = mesh2.GetIndexCount(0),
                instanceCount = 2,
                startIndex = mesh2.GetIndexStart(0),
                baseVertexIndex = mesh2.GetBaseVertex(0),
                startInstance = 3,
            },
            new GraphicsBuffer.IndirectDrawIndexedArgs
            {
                indexCountPerInstance = mesh2.GetIndexCount(1),
                instanceCount = 1,
                startIndex = mesh2.GetIndexStart(1),
                baseVertexIndex = mesh2.GetBaseVertex(1),
                startInstance = 5,
            },
            new GraphicsBuffer.IndirectDrawIndexedArgs
            {
                indexCountPerInstance = mesh2.GetIndexCount(0),
                instanceCount = 1,
                startIndex = mesh2.GetIndexStart(0),
                baseVertexIndex = mesh2.GetBaseVertex(0),
                startInstance = 2,
            },
        });

        var notIndirectBuf = Disp(new GraphicsBuffer(GraphicsBuffer.Target.Structured, 3, GraphicsBuffer.IndirectDrawIndexedArgs.size));

        var cases = new List<(string key, Action draw)>();
        void Add(string key, Action draw) => cases.Add(("ind." + key, draw));

        RenderParams Rp(Material m) => new RenderParams(m) { camera = cam, worldBounds = bigBounds };

        // RenderPrimitivesIndirect
        Add("rpi.single.helper", () => { matNonIdx.SetFloat("_RawMode", 0f); Graphics.RenderPrimitivesIndirect(Rp(matNonIdx), MeshTopology.Triangles, nonIdxArgs, 1, 0); });
        Add("rpi.single.raw", () => { matNonIdx.SetFloat("_RawMode", 1f); Graphics.RenderPrimitivesIndirect(Rp(matNonIdx), MeshTopology.Triangles, nonIdxArgs, 1, 0); });
        Add("rpi.multi.helper", () => { matNonIdx.SetFloat("_RawMode", 0f); Graphics.RenderPrimitivesIndirect(Rp(matNonIdx), MeshTopology.Triangles, nonIdxArgs, 3, 0); });
        Add("rpi.startcmd.helper", () => { matNonIdx.SetFloat("_RawMode", 0f); Graphics.RenderPrimitivesIndirect(Rp(matNonIdx), MeshTopology.Triangles, nonIdxArgs, 2, 1); });
        Add("rpi.startcmd.raw", () => { matNonIdx.SetFloat("_RawMode", 1f); Graphics.RenderPrimitivesIndirect(Rp(matNonIdx), MeshTopology.Triangles, nonIdxArgs, 2, 1); });
        Add("rpi.zero_cmds", () => { matNonIdx.SetFloat("_RawMode", 0f); Graphics.RenderPrimitivesIndirect(Rp(matNonIdx), MeshTopology.Triangles, nonIdxArgs, 0, 0); });

        // RenderPrimitivesIndexedIndirect
        Add("rpii.multi_start.helper", () => { matIdx.SetFloat("_RawMode", 0f); Graphics.RenderPrimitivesIndexedIndirect(Rp(matIdx), MeshTopology.Triangles, idx16, procIdxArgs, 2, 1); });
        Add("rpii.multi_start.raw", () => { matIdx.SetFloat("_RawMode", 1f); Graphics.RenderPrimitivesIndexedIndirect(Rp(matIdx), MeshTopology.Triangles, idx16, procIdxArgs, 2, 1); });

        // RenderMeshIndirect
        Add("rmi.sub0.helper", () => { matMesh.SetFloat("_RawMode", 0f); Graphics.RenderMeshIndirect(Rp(matMesh), mesh2, meshArgs, 1, 0); });
        Add("rmi.sub0.raw", () => { matMesh.SetFloat("_RawMode", 1f); Graphics.RenderMeshIndirect(Rp(matMesh), mesh2, meshArgs, 1, 0); });
        Add("rmi.sub1.helper", () => { matMesh.SetFloat("_RawMode", 0f); Graphics.RenderMeshIndirect(Rp(matMesh), mesh2, meshArgs, 1, 1); });
        Add("rmi.multi_start.helper", () => { matMesh.SetFloat("_RawMode", 0f); Graphics.RenderMeshIndirect(Rp(matMesh), mesh2, meshArgs, 2, 1); });
        Add("rmi.multi_start.raw", () => { matMesh.SetFloat("_RawMode", 1f); Graphics.RenderMeshIndirect(Rp(matMesh), mesh2, meshArgs, 2, 1); });
        Add("rmi.worldbounds.center", () =>
        {
            matMesh.SetFloat("_RawMode", 2f);
            var rp = new RenderParams(matMesh) { camera = cam, worldBounds = new Bounds(new Vector3(3f, 5f, 7f), new Vector3(20f, 20f, 20f)) };
            Graphics.RenderMeshIndirect(rp, mesh2, meshArgs, 1, 0);
        });
        Add("rmi.zero_cmds", () => { matMesh.SetFloat("_RawMode", 0f); Graphics.RenderMeshIndirect(Rp(matMesh), mesh2, meshArgs, 0, 0); });

        // Validation / error cases
        Add("arg.rpi.buf.null", () => Graphics.RenderPrimitivesIndirect(Rp(matNonIdx), MeshTopology.Triangles, null, 1, 0));
        Add("arg.rmi.buf.null", () => Graphics.RenderMeshIndirect(Rp(matMesh), mesh2, null, 1, 0));
        Add("arg.rmi.mesh.null", () => Graphics.RenderMeshIndirect(Rp(matMesh), null, meshArgs, 1, 0));
        Add("arg.rpi.mat.null", () => Graphics.RenderPrimitivesIndirect(new RenderParams(null) { camera = cam, worldBounds = bigBounds }, MeshTopology.Triangles, nonIdxArgs, 1, 0));
        Add("arg.rmi.mat.null", () => Graphics.RenderMeshIndirect(new RenderParams(null) { camera = cam, worldBounds = bigBounds }, mesh2, meshArgs, 1, 0));
        Add("arg.rpi.not_indirect", () => Graphics.RenderPrimitivesIndirect(Rp(matNonIdx), MeshTopology.Triangles, notIndirectBuf, 1, 0));
        Add("arg.rmi.not_indirect", () => Graphics.RenderMeshIndirect(Rp(matMesh), mesh2, notIndirectBuf, 1, 0));
        Add("arg.rpi.oob", () => Graphics.RenderPrimitivesIndirect(Rp(matNonIdx), MeshTopology.Triangles, nonIdxArgs, 2, 2));
        Add("arg.rmi.oob", () => Graphics.RenderMeshIndirect(Rp(matMesh), mesh2, meshArgs, 2, 2));
        Add("arg.rpii.oob", () => Graphics.RenderPrimitivesIndexedIndirect(Rp(matIdx), MeshTopology.Triangles, idx16, procIdxArgs, 2, 2));
        Add("arg.rpi.neg_count", () => Graphics.RenderPrimitivesIndirect(Rp(matNonIdx), MeshTopology.Triangles, nonIdxArgs, -1, 0));
        Add("arg.rmi.neg_count", () => Graphics.RenderMeshIndirect(Rp(matMesh), mesh2, meshArgs, -1, 0));

        foreach (var c in cases)
        {
            TryCall(c.key, c.draw);
            m_Logs.Clear();
            cam.Render();
            if (m_Logs.Count > 0) Record(c.key + ".renderlog", string.Join(" | ", m_Logs));
            Record(c.key + ".px", ReadGrid(rt, cpu));
            yield return null;
        }
    }

    // =========================================================================
    // Section 3: Texture.wrapModeW on Texture3D (and 3D RenderTexture)
    // =========================================================================

    void RunWrapModeW()
    {
        var tex = Own(new Texture3D(2, 2, 4, TextureFormat.RGBAFloat, false));
        Record("wrapw.api.defaults", $"{tex.wrapMode},{tex.wrapModeU},{tex.wrapModeV},{tex.wrapModeW}");

        tex.wrapModeU = TextureWrapMode.Clamp;
        tex.wrapModeV = TextureWrapMode.Mirror;
        tex.wrapModeW = TextureWrapMode.MirrorOnce;
        Record("wrapw.api.independent", $"{tex.wrapMode},{tex.wrapModeU},{tex.wrapModeV},{tex.wrapModeW}");

        tex.wrapMode = TextureWrapMode.Mirror;
        Record("wrapw.api.set_all", $"{tex.wrapMode},{tex.wrapModeU},{tex.wrapModeV},{tex.wrapModeW}");

        tex.wrapModeW = TextureWrapMode.Repeat;
        Record("wrapw.api.set_w_only", $"{tex.wrapMode},{tex.wrapModeU},{tex.wrapModeV},{tex.wrapModeW}");

        tex.wrapModeU = TextureWrapMode.Clamp;
        Record("wrapw.api.set_u_only", $"{tex.wrapMode},{tex.wrapModeU},{tex.wrapModeV},{tex.wrapModeW}");

        // Fill 2x2x4 Texture3D with exact dyadic values:
        // x=0: slice z => (2*z + 1)/8 = 0.125, 0.375, 0.625, 0.875
        // x=1: slice z => (2*z + 2)/8 = 0.250, 0.500, 0.750, 1.000
        var colors = new Color[2 * 2 * 4];
        for (int z = 0; z < 4; z++)
        {
            for (int y = 0; y < 2; y++)
            {
                for (int x = 0; x < 2; x++)
                {
                    float val = x == 0 ? (2 * z + 1) * 0.125f : (2 * z + 2) * 0.125f;
                    colors[(z * 2 + y) * 2 + x] = new Color(val, 0f, 0f, 1f);
                }
            }
        }
        tex.SetPixels(colors);
        tex.filterMode = FilterMode.Point;
        tex.wrapModeU = TextureWrapMode.Clamp;
        tex.wrapModeV = TextureWrapMode.Clamp;
        tex.wrapModeW = TextureWrapMode.Mirror;
        tex.Apply(false);

        var rt = Own(new RenderTexture(1, 1, 0, RenderTextureFormat.ARGBFloat, RenderTextureReadWrite.Linear));
        rt.Create();
        var cpu = Own(new Texture2D(1, 1, TextureFormat.RGBAFloat, false, true));
        var mat = Own(new Material(Shader.Find("Probe/RenderIndirectWrapW/WrapW3D")));
        mat.SetTexture("_Vol", tex);
        mat.SetFloat("_SamplerMode", 0f);
        mat.SetVector("_UV", new Vector4(0.25f, 0.25f, 0f, 0f));

        // Sample immediately after Apply() with wrapModeW set before Apply()
        var wNeg = new Vector4(-1.375f, -0.625f, -0.125f, 0.125f);
        var wMid = new Vector4(0.375f, 0.625f, 0.875f, 1.125f);
        var wHigh = new Vector4(1.375f, 1.625f, 2.125f, 2.375f);

        string SampleBatch(Vector4 ws)
        {
            mat.SetVector("_Ws", ws);
            Graphics.Blit(null, rt, mat);
            return ReadFloat4(rt, cpu);
        }

        Record("wrapw.gpu.before_apply.neg", SampleBatch(wNeg));
        Record("wrapw.gpu.before_apply.high", SampleBatch(wHigh));

        // Live updates (no Apply()) across all 4 wrapModeW values with U/V kept Clamp!
        var modes = new[] { TextureWrapMode.Repeat, TextureWrapMode.Clamp, TextureWrapMode.Mirror, TextureWrapMode.MirrorOnce };
        foreach (var mode in modes)
        {
            tex.filterMode = FilterMode.Point;
            tex.wrapModeU = TextureWrapMode.Clamp;
            tex.wrapModeV = TextureWrapMode.Clamp;
            tex.wrapModeW = mode;
            mat.SetFloat("_SamplerMode", 0f);
            mat.SetVector("_UV", new Vector4(0.25f, 0.25f, 0f, 0f));
            Record("wrapw.gpu.point." + mode + ".neg", SampleBatch(wNeg));
            Record("wrapw.gpu.point." + mode + ".mid", SampleBatch(wMid));
            Record("wrapw.gpu.point." + mode + ".high", SampleBatch(wHigh));

            // Control: U out-of-range (+1.25 -> Clamp selects x=1) while W wraps according to wrapModeW
            mat.SetVector("_UV", new Vector4(1.25f, 0.25f, 0f, 0f));
            Record("wrapw.gpu.point." + mode + ".u_clamped", SampleBatch(wHigh));

            // Bilinear boundary control along W (samples right on/across W=0 and W=1 boundaries)
            tex.filterMode = FilterMode.Bilinear;
            mat.SetVector("_UV", new Vector4(0.25f, 0.25f, 0f, 0f));
            Record("wrapw.gpu.bilinear." + mode + ".edge", SampleBatch(new Vector4(-0.0625f, 0.0f, 1.0f, 1.0625f)));
        }

        // Inline sampler W-axis override control (Vulkan honors inline W; OpenGL Core uses texture's own Clamp)
        tex.filterMode = FilterMode.Point;
        tex.wrapModeU = TextureWrapMode.Clamp;
        tex.wrapModeV = TextureWrapMode.Clamp;
        tex.wrapModeW = TextureWrapMode.Clamp;
        mat.SetVector("_UV", new Vector4(0.25f, 0.25f, 0f, 0f));
        for (int sm = 1; sm <= 3; sm++)
        {
            mat.SetFloat("_SamplerMode", sm);
            Record("wrapw.gpu.inline." + sm + ".neg", SampleBatch(wNeg));
            Record("wrapw.gpu.inline." + sm + ".high", SampleBatch(wHigh));
        }

        // Control: 3D RenderTexture wrapModeW
        var volRt = Own(new RenderTexture(2, 2, 0, RenderTextureFormat.ARGBFloat, RenderTextureReadWrite.Linear)
        {
            dimension = TextureDimension.Tex3D,
            volumeDepth = 4,
            filterMode = FilterMode.Point,
            wrapModeU = TextureWrapMode.Clamp,
            wrapModeV = TextureWrapMode.Clamp,
            wrapModeW = TextureWrapMode.Clamp,
        });
        volRt.Create();
        for (int z = 0; z < 4; z++) Graphics.CopyTexture(tex, z, 0, volRt, z, 0);
        mat.SetTexture("_Vol", volRt);
        mat.SetFloat("_SamplerMode", 0f);
        mat.SetVector("_UV", new Vector4(0.25f, 0.25f, 0f, 0f));
        foreach (var mode in modes)
        {
            volRt.wrapModeW = mode;
            Record("wrapw.gpu.rt3d." + mode + ".neg", SampleBatch(wNeg));
            Record("wrapw.gpu.rt3d." + mode + ".high", SampleBatch(wHigh));
        }
    }
}
