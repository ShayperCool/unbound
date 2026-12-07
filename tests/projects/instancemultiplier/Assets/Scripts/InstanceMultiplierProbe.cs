using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.UIElements;

public class UitkProbe : MonoBehaviour
{
    public UIDocument document;
    public Texture2D picture;

    const int W = 16;
    const int H = 1;

    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<string> m_Logs = new List<string>();
    readonly List<UnityEngine.Object> m_Owned = new List<UnityEngine.Object>();
    readonly List<IDisposable> m_Disposables = new List<IDisposable>();

    RenderTexture m_Rt;
    RenderTexture m_RtAlt;
    Texture2D m_Readback;
    Texture2D m_DummyTex;
    Mesh m_Quad;
    Mesh m_Quad2;
    Material m_RawMat;
    Material m_InstOffMat;
    Material m_InstOnMat;
    Material m_ProcMat;
    Material m_BlitMat;
    GraphicsBuffer m_Idx16;
    GraphicsBuffer m_Idx32;
    ComputeBuffer m_CbIndexedArgs;
    GraphicsBuffer m_GbIndexedArgs;
    ComputeBuffer m_CbNonIndexedArgs;
    GraphicsBuffer m_GbNonIndexedArgs;
    ComputeBuffer m_CbIndexedStartInstArgs;
    ComputeBuffer m_CbNonIndexedStartInstArgs;
    GraphicsBuffer m_RpIndexedArgs;
    GraphicsBuffer m_RpNonIndexedArgs;
    Camera m_Cam;
    GameObject m_CamGo;
    Matrix4x4[] m_Matrices;

    T Own<T>(T obj) where T : UnityEngine.Object { m_Owned.Add(obj); return obj; }
    T Disp<T>(T obj) where T : IDisposable { m_Disposables.Add(obj); return obj; }

    IEnumerator Start()
    {
        var outDir = Environment.GetEnvironmentVariable("INSTANCE_MULTIPLIER_OUT");
        if (string.IsNullOrEmpty(outDir)) outDir = Path.Combine(Application.temporaryCachePath, "instancemultiplier");
        Directory.CreateDirectory(outDir);
        var outPath = Path.Combine(outDir, "values.jsonl");

        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type == LogType.Error || type == LogType.Exception || type == LogType.Assert)
                m_Logs.Add(type + ":" + cond);
        };
        Application.logMessageReceived += onLog;

        bool finished = false;
        try
        {
            try
            {
                Record("device.type", SystemInfo.graphicsDeviceType.ToString());
                SetupResources();

                TestCommandBufferDrawMesh();
                TestCommandBufferDrawMultipleMeshes();
                TestCommandBufferDrawRenderer();
                TestCommandBufferDrawMeshInstanced();
                TestCommandBufferDrawMeshInstancedProcedural();
                TestCommandBufferDrawProcedural();
                TestCommandBufferIndirect();
                TestCommandBufferBlit();
                TestPersistenceAndTransitions();
                TestGraphicsCameraDraws();
                TestGraphicsImmediateDraws();
                TestZeroAndNegativeInstanceCounts();
                TestCameraAttachedCommandBuffer();

                // Frame boundary persistence test.
                SetMultiplier(3);
            }
            catch (Exception ex)
            {
                Record("fatal", ex.GetType().Name + ": " + ex.Message);
                yield break;
            }
            yield return null;
            try
            {
                {
                    using var cmd = new CommandBuffer();
                    cmd.SetRenderTarget(m_Rt);
                    cmd.ClearRenderTarget(false, true, Color.clear);
                    cmd.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0);
                    Graphics.ExecuteCommandBuffer(cmd);
                }
                Record("persist.next_frame.draw_mesh", ReadRow(m_Rt));
                SetMultiplier(1);
                {
                    using var cmd = new CommandBuffer();
                    cmd.SetRenderTarget(m_Rt);
                    cmd.ClearRenderTarget(false, true, Color.clear);
                    cmd.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0);
                    Graphics.ExecuteCommandBuffer(cmd);
                }
                Record("persist.next_frame.after_reset", ReadRow(m_Rt));

                Record("logs.count", m_Logs.Count.ToString());
                for (int i = 0; i < m_Logs.Count; i++)
                    Record("logs." + i, m_Logs[i]);

                m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
                finished = true;
            }
            catch (Exception ex)
            {
                Record("fatal", ex.GetType().Name + ": " + ex.Message);
            }
        }
        finally
        {
            SetMultiplier(1);
            Application.logMessageReceived -= onLog;
            foreach (var d in m_Disposables) { try { d.Dispose(); } catch { } }
            foreach (var o in m_Owned) { if (o != null) DestroyImmediate(o); }
            if (m_CamGo != null) DestroyImmediate(m_CamGo);
            if (!finished) Record("aborted", "true");
            File.WriteAllText(outPath, m_Out.ToString());
#if UNITY_EDITOR
            UnityEditor.EditorApplication.Exit(0);
#else
            Application.Quit(0);
#endif
        }
    }

    void SetupResources()
    {
        m_Rt = Own(new RenderTexture(W, H, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear));
        m_Rt.Create();
        m_RtAlt = Own(new RenderTexture(W, H, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear));
        m_RtAlt.Create();
        m_Readback = Own(new Texture2D(W, H, TextureFormat.RGBA32, false, true));
        m_DummyTex = Own(new Texture2D(2, 2, TextureFormat.RGBA32, false, true));
        m_DummyTex.SetPixels(new[] { Color.white, Color.white, Color.white, Color.white });
        m_DummyTex.Apply();

        m_Quad = Own(new Mesh());
        m_Quad.vertices = new[]
        {
            new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(1, 1, 0), new Vector3(0, 1, 0)
        };
        m_Quad.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        m_Quad.bounds = new Bounds(Vector3.zero, Vector3.one * 100f);

        m_Quad2 = Own(new Mesh());
        m_Quad2.vertices = new[]
        {
            new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(1, 1, 0), new Vector3(0, 1, 0)
        };
        m_Quad2.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        m_Quad2.bounds = new Bounds(Vector3.zero, Vector3.one * 100f);

        m_RawMat = Own(new Material(Shader.Find("Probe/InstanceMultiplier/MeshIdRaw")));
        m_RawMat.SetFloat("_Tag", 1f);

        m_InstOffMat = Own(new Material(Shader.Find("Probe/InstanceMultiplier/MeshIdInstanced")) { enableInstancing = false });
        m_InstOnMat = Own(new Material(Shader.Find("Probe/InstanceMultiplier/MeshIdInstanced")) { enableInstancing = true });

        m_ProcMat = Own(new Material(Shader.Find("Probe/InstanceMultiplier/ProceduralId")));
        m_ProcMat.SetFloat("_Tag", 1f);

        m_BlitMat = Own(new Material(Shader.Find("Probe/InstanceMultiplier/BlitId")));
        m_BlitMat.SetFloat("_Tag", 1f);

        m_Idx16 = Disp(new GraphicsBuffer(GraphicsBuffer.Target.Index, 6, 2));
        m_Idx16.SetData(new ushort[] { 0, 1, 2, 3, 4, 5 });
        m_Idx32 = Disp(new GraphicsBuffer(GraphicsBuffer.Target.Index, 6, 4));
        m_Idx32.SetData(new uint[] { 0, 1, 2, 3, 4, 5 });

        // Indexed indirect args: indexCountPerInstance=6, instanceCount=2, startIndex=0, baseVertex=0, startInstance=0
        m_CbIndexedArgs = Disp(new ComputeBuffer(5, 4, ComputeBufferType.IndirectArguments));
        m_CbIndexedArgs.SetData(new uint[] { 6, 2, 0, 0, 0 });
        m_GbIndexedArgs = Disp(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 5, 4));
        m_GbIndexedArgs.SetData(new uint[] { 6, 2, 0, 0, 0 });

        // Non-indexed indirect args: vertexCountPerInstance=6, instanceCount=2, startVertex=0, startInstance=0
        m_CbNonIndexedArgs = Disp(new ComputeBuffer(4, 4, ComputeBufferType.IndirectArguments));
        m_CbNonIndexedArgs.SetData(new uint[] { 6, 2, 0, 0 });
        m_GbNonIndexedArgs = Disp(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 4, 4));
        m_GbNonIndexedArgs.SetData(new uint[] { 6, 2, 0, 0 });

        // Indirect args with startInstance=1
        m_CbIndexedStartInstArgs = Disp(new ComputeBuffer(5, 4, ComputeBufferType.IndirectArguments));
        m_CbIndexedStartInstArgs.SetData(new uint[] { 6, 2, 0, 0, 1 });
        m_CbNonIndexedStartInstArgs = Disp(new ComputeBuffer(4, 4, ComputeBufferType.IndirectArguments));
        m_CbNonIndexedStartInstArgs.SetData(new uint[] { 6, 2, 0, 1 });

        // RenderParams indirect arg structs
        m_RpIndexedArgs = Disp(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawIndexedArgs.size));
        m_RpIndexedArgs.SetData(new[]
        {
            new GraphicsBuffer.IndirectDrawIndexedArgs
            {
                indexCountPerInstance = 6,
                instanceCount = 2,
                startIndex = 0,
                baseVertexIndex = 0,
                startInstance = 0
            }
        });
        m_RpNonIndexedArgs = Disp(new GraphicsBuffer(GraphicsBuffer.Target.IndirectArguments, 1, GraphicsBuffer.IndirectDrawArgs.size));
        m_RpNonIndexedArgs.SetData(new[]
        {
            new GraphicsBuffer.IndirectDrawArgs
            {
                vertexCountPerInstance = 6,
                instanceCount = 2,
                startVertex = 0,
                startInstance = 0
            }
        });

        m_CamGo = new GameObject("ProbeCamera");
        m_Cam = m_CamGo.AddComponent<Camera>();
        m_Cam.enabled = false;
        m_Cam.targetTexture = m_Rt;
        m_Cam.clearFlags = CameraClearFlags.SolidColor;
        m_Cam.backgroundColor = Color.clear;
        m_Cam.orthographic = true;
        m_Cam.orthographicSize = 5f;
        m_Cam.nearClipPlane = 0.1f;
        m_Cam.farClipPlane = 20f;
        m_Cam.transform.position = new Vector3(0, 0, -5f);
        m_Cam.cullingMask = 1 << 8;

        m_Matrices = new[]
        {
            Matrix4x4.identity,
            Matrix4x4.identity,
            Matrix4x4.identity,
            Matrix4x4.identity
        };
    }

    static void SetMultiplier(uint m)
    {
        using var cmd = new CommandBuffer();
        cmd.SetInstanceMultiplier(m);
        Graphics.ExecuteCommandBuffer(cmd);
    }

    string RunCmd(Action<CommandBuffer> draw, uint? multiplier = null, bool reset = true)
    {
        using var cmd = new CommandBuffer();
        cmd.SetRenderTarget(m_Rt);
        cmd.ClearRenderTarget(false, true, Color.clear);
        if (multiplier.HasValue) cmd.SetInstanceMultiplier(multiplier.Value);
        draw(cmd);
        if (reset) cmd.SetInstanceMultiplier(1);
        Graphics.ExecuteCommandBuffer(cmd);
        return ReadRow(m_Rt);
    }

    void RunCmdTry(string key, Action<CommandBuffer> draw, uint? multiplier = null, bool reset = true)
    {
        try
        {
            var row = RunCmd(draw, multiplier, reset);
            Record(key + ".ok", "true");
            Record(key, row);
        }
        catch (Exception ex)
        {
            SetMultiplier(1);
            Record(key + ".error", ex.GetType().Name + ": " + ex.Message);
        }
    }

    string ReadRow(RenderTexture rt)
    {
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        m_Readback.ReadPixels(new Rect(0, 0, W, H), 0, 0, false);
        m_Readback.Apply(false, false);
        RenderTexture.active = prev;
        var px = m_Readback.GetPixels32();
        var sb = new StringBuilder(W * 9);
        for (int i = 0; i < px.Length; i++)
        {
            if (i > 0) sb.Append(' ');
            sb.AppendFormat("{0:x2}{1:x2}{2:x2}{3:x2}", px[i].r, px[i].g, px[i].b, px[i].a);
        }
        return sb.ToString();
    }

    void TestCommandBufferDrawMesh()
    {
        // Default state before any SetInstanceMultiplier
        Record("cmd.draw_mesh.default", RunCmd(c => c.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0), multiplier: null, reset: false));

        foreach (uint m in new uint[] { 0, 1, 2, 3 })
        {
            Record("cmd.draw_mesh.raw.pass0.m" + m, RunCmd(c => c.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0), m));
            Record("cmd.draw_mesh.raw.allpass.m" + m, RunCmd(c => c.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, -1), m));
            Record("cmd.draw_mesh.inst_off.pass0.m" + m, RunCmd(c => c.DrawMesh(m_Quad, Matrix4x4.identity, m_InstOffMat, 0, 0), m));
            Record("cmd.draw_mesh.inst_on.pass0.m" + m, RunCmd(c => c.DrawMesh(m_Quad, Matrix4x4.identity, m_InstOnMat, 0, 0), m));
            Record("cmd.draw_mesh.inst_on.allpass.m" + m, RunCmd(c => c.DrawMesh(m_Quad, Matrix4x4.identity, m_InstOnMat, 0, -1), m));
        }
    }

    void TestCommandBufferDrawMultipleMeshes()
    {
        var meshes = new[] { m_Quad, m_Quad2 };
        var mats = new[] { Matrix4x4.identity, Matrix4x4.identity };
        var subsets = new[] { 0, 0 };
        foreach (uint m in new uint[] { 1, 2, 3 })
        {
            Record("cmd.draw_multiple.raw.m" + m, RunCmd(c => c.DrawMultipleMeshes(mats, meshes, subsets, 2, m_RawMat, 0, null), m));
        }
    }

    void TestCommandBufferDrawRenderer()
    {
        var go = new GameObject("ProbeMeshRenderer");
        var mf = go.AddComponent<MeshFilter>();
        mf.sharedMesh = m_Quad;
        var mr = go.AddComponent<MeshRenderer>();
        mr.sharedMaterial = m_RawMat;
        try
        {
            foreach (uint m in new uint[] { 0, 1, 2, 3 })
            {
                Record("cmd.draw_renderer.raw.pass0.m" + m, RunCmd(c => c.DrawRenderer(mr, m_RawMat, 0, 0), m));
                Record("cmd.draw_renderer.raw.allpass.m" + m, RunCmd(c => c.DrawRenderer(mr, m_RawMat, 0, -1), m));
                Record("cmd.draw_renderer.inst_off.pass0.m" + m, RunCmd(c => c.DrawRenderer(mr, m_InstOffMat, 0, 0), m));
                Record("cmd.draw_renderer.inst_on.pass0.m" + m, RunCmd(c => c.DrawRenderer(mr, m_InstOnMat, 0, 0), m));
                Record("cmd.draw_renderer.inst_on.allpass.m" + m, RunCmd(c => c.DrawRenderer(mr, m_InstOnMat, 0, -1), m));
            }
        }
        finally
        {
            DestroyImmediate(go);
        }
    }

    string TryRunCmd(Action<CommandBuffer> draw, uint? multiplier = null, bool reset = true)
    {
        try
        {
            return RunCmd(draw, multiplier, reset);
        }
        catch (Exception ex)
        {
            if (reset) SetMultiplier(1);
            return "ERR:" + ex.GetType().Name + ":" + ex.Message;
        }
    }

    void TestCommandBufferDrawMeshInstanced()
    {
        foreach (uint m in new uint[] { 0, 1, 2, 3 })
        {
            Record("cmd.draw_mesh_instanced.c1.pass0.m" + m, RunCmd(c => c.DrawMeshInstanced(m_Quad, 0, m_InstOnMat, 0, m_Matrices, 1), m));
            Record("cmd.draw_mesh_instanced.c2.pass0.m" + m, RunCmd(c => c.DrawMeshInstanced(m_Quad, 0, m_InstOnMat, 0, m_Matrices, 2), m));
            Record("cmd.draw_mesh_instanced.c2.allpass.m" + m, RunCmd(c => c.DrawMeshInstanced(m_Quad, 0, m_InstOnMat, -1, m_Matrices, 2), m));
            Record("cmd.draw_mesh_instanced.c0.pass0.m" + m, TryRunCmd(c => c.DrawMeshInstanced(m_Quad, 0, m_InstOnMat, 0, m_Matrices, 0), m));
        }
    }

    void TestCommandBufferDrawMeshInstancedProcedural()
    {
        foreach (uint m in new uint[] { 0, 1, 2, 3 })
        {
            Record("cmd.draw_mesh_instanced_proc.raw.c1.m" + m, RunCmd(c => c.DrawMeshInstancedProcedural(m_Quad, 0, m_RawMat, 0, 1), m));
            Record("cmd.draw_mesh_instanced_proc.raw.c2.m" + m, RunCmd(c => c.DrawMeshInstancedProcedural(m_Quad, 0, m_RawMat, 0, 2), m));
            Record("cmd.draw_mesh_instanced_proc.raw.c2.allpass.m" + m, RunCmd(c => c.DrawMeshInstancedProcedural(m_Quad, 0, m_RawMat, -1, 2), m));
            Record("cmd.draw_mesh_instanced_proc.raw.c0.m" + m, TryRunCmd(c => c.DrawMeshInstancedProcedural(m_Quad, 0, m_RawMat, 0, 0), m));
            Record("cmd.draw_mesh_instanced_proc.inst.c2.m" + m, RunCmd(c => c.DrawMeshInstancedProcedural(m_Quad, 0, m_InstOnMat, 0, 2), m));
        }
    }

    void TestCommandBufferDrawProcedural()
    {
        foreach (uint m in new uint[] { 0, 1, 2, 3 })
        {
            Record("cmd.draw_proc.c1.m" + m, RunCmd(c => c.DrawProcedural(Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, 6, 1), m));
            Record("cmd.draw_proc.c2.m" + m, RunCmd(c => c.DrawProcedural(Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, 6, 2), m));
            Record("cmd.draw_proc.c2.allpass.m" + m, RunCmd(c => c.DrawProcedural(Matrix4x4.identity, m_ProcMat, -1, MeshTopology.Triangles, 6, 2), m));
            Record("cmd.draw_proc.c0.m" + m, TryRunCmd(c => c.DrawProcedural(Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, 6, 0), m));
            Record("cmd.draw_proc_idx16.c1.m" + m, RunCmd(c => c.DrawProcedural(m_Idx16, Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, 6, 1), m));
            Record("cmd.draw_proc_idx16.c2.m" + m, RunCmd(c => c.DrawProcedural(m_Idx16, Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, 6, 2), m));
            Record("cmd.draw_proc_idx32.c2.m" + m, RunCmd(c => c.DrawProcedural(m_Idx32, Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, 6, 2), m));
            Record("cmd.draw_proc_idx16.c0.m" + m, TryRunCmd(c => c.DrawProcedural(m_Idx16, Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, 6, 0), m));
        }
    }

    void TestCommandBufferIndirect()
    {
        Record("cmd.indirect.mesh.cb.m3", RunCmd(c => c.DrawMeshInstancedIndirect(m_Quad, 0, m_RawMat, 0, m_CbIndexedArgs, 0), 3));
        Record("cmd.indirect.mesh.gb.m3", RunCmd(c => c.DrawMeshInstancedIndirect(m_Quad, 0, m_RawMat, 0, m_GbIndexedArgs, 0), 3));
        Record("cmd.indirect.mesh.startinst1.m3", RunCmd(c => c.DrawMeshInstancedIndirect(m_Quad, 0, m_RawMat, 0, m_CbIndexedStartInstArgs, 0), 3));
        Record("cmd.indirect.proc.cb.m3", RunCmd(c => c.DrawProceduralIndirect(Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, m_CbNonIndexedArgs, 0), 3));
        Record("cmd.indirect.proc.gb.m3", RunCmd(c => c.DrawProceduralIndirect(Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, m_GbNonIndexedArgs, 0), 3));
        Record("cmd.indirect.proc.startinst1.m3", RunCmd(c => c.DrawProceduralIndirect(Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, m_CbNonIndexedStartInstArgs, 0), 3));
        Record("cmd.indirect.proc_idx16.cb.m3", RunCmd(c => c.DrawProceduralIndirect(m_Idx16, Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, m_CbIndexedArgs, 0), 3));
        Record("cmd.indirect.proc_idx32.gb.m3", RunCmd(c => c.DrawProceduralIndirect(m_Idx32, Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, m_GbIndexedArgs, 0), 3));
        Record("cmd.indirect.proc_idx16.startinst1.m3", RunCmd(c => c.DrawProceduralIndirect(m_Idx16, Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, m_CbIndexedStartInstArgs, 0), 3));
    }

    void TestCommandBufferBlit()
    {
        foreach (uint m in new uint[] { 1, 3 })
        {
            using var cmd = new CommandBuffer();
            cmd.SetRenderTarget(m_Rt);
            cmd.ClearRenderTarget(false, true, Color.clear);
            cmd.SetInstanceMultiplier(m);
            cmd.Blit(m_DummyTex, m_Rt, m_BlitMat, 0);
            cmd.SetInstanceMultiplier(1);
            Graphics.ExecuteCommandBuffer(cmd);
            Record("cmd.blit.m" + m, ReadRow(m_Rt));
        }
    }

    void TestPersistenceAndTransitions()
    {
        // Transitions within one CommandBuffer: 2 -> draw(rt1) -> 3 -> draw(rt2) -> 0 -> draw(rt1)
        using (var cmd = new CommandBuffer())
        {
            cmd.SetRenderTarget(m_Rt);
            cmd.ClearRenderTarget(false, true, Color.clear);
            cmd.SetInstanceMultiplier(2);
            cmd.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0);
            cmd.SetRenderTarget(m_RtAlt);
            cmd.ClearRenderTarget(false, true, Color.clear);
            cmd.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0);
            cmd.SetInstanceMultiplier(1);
            Graphics.ExecuteCommandBuffer(cmd);
        }
        Record("persist.within_cmd.rt1_m2", ReadRow(m_Rt));
        Record("persist.within_cmd.rt2_after_switch_m2", ReadRow(m_RtAlt));

        // Reset via 0 inside same CommandBuffer
        using (var cmd = new CommandBuffer())
        {
            cmd.SetRenderTarget(m_Rt);
            cmd.ClearRenderTarget(false, true, Color.clear);
            cmd.SetInstanceMultiplier(3);
            cmd.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0);
            cmd.SetRenderTarget(m_RtAlt);
            cmd.ClearRenderTarget(false, true, Color.clear);
            cmd.SetInstanceMultiplier(0);
            cmd.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0);
            Graphics.ExecuteCommandBuffer(cmd);
        }
        Record("persist.reset_zero.before_m3", ReadRow(m_Rt));
        Record("persist.reset_zero.after_m0", ReadRow(m_RtAlt));

        // Reset via 1 inside same CommandBuffer
        using (var cmd = new CommandBuffer())
        {
            cmd.SetRenderTarget(m_Rt);
            cmd.ClearRenderTarget(false, true, Color.clear);
            cmd.SetInstanceMultiplier(3);
            cmd.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0);
            cmd.SetRenderTarget(m_RtAlt);
            cmd.ClearRenderTarget(false, true, Color.clear);
            cmd.SetInstanceMultiplier(1);
            cmd.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0);
            Graphics.ExecuteCommandBuffer(cmd);
        }
        Record("persist.reset_one.before_m3", ReadRow(m_Rt));
        Record("persist.reset_one.after_m1", ReadRow(m_RtAlt));

        // Across separate CommandBuffers
        SetMultiplier(3);
        Record("persist.cross_buffer.draw_mesh", RunCmd(c => c.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0), multiplier: null, reset: false));
        Record("persist.cross_buffer.draw_proc", RunCmd(c => c.DrawProcedural(Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, 6, 2), multiplier: null, reset: false));
        SetMultiplier(1);
        Record("persist.cross_buffer.after_reset", RunCmd(c => c.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0), multiplier: null, reset: false));
    }

    void TestGraphicsCameraDraws()
    {
        var bounds = new Bounds(Vector3.zero, Vector3.one * 100f);

        string RenderCam(uint m, Action queue, bool reset = true)
        {
            SetMultiplier(m);
            queue();
            m_Cam.Render();
            var row = ReadRow(m_Rt);
            if (reset) SetMultiplier(1);
            return row;
        }

        foreach (uint m in new uint[] { 1, 2 })
        {
            Record("gfx.cam.draw_mesh.raw.m" + m, RenderCam(m, () =>
                Graphics.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 8, m_Cam, 0)));
            Record("gfx.cam.render_mesh.raw.m" + m, RenderCam(m, () =>
                Graphics.RenderMesh(new RenderParams(m_RawMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, m_Quad, 0, Matrix4x4.identity)));
            Record("gfx.cam.draw_mesh_instanced.m" + m, RenderCam(m, () =>
                Graphics.DrawMeshInstanced(m_Quad, 0, m_InstOnMat, m_Matrices, 2, null, ShadowCastingMode.Off, false, 8, m_Cam)));
            Record("gfx.cam.render_mesh_instanced.m" + m, RenderCam(m, () =>
                Graphics.RenderMeshInstanced(new RenderParams(m_InstOnMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, m_Quad, 0, m_Matrices, 2)));
            Record("gfx.cam.render_mesh_instanced.start1.m" + m, RenderCam(m, () =>
                Graphics.RenderMeshInstanced(new RenderParams(m_InstOnMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, m_Quad, 0, m_Matrices, 2, 1)));
            Record("gfx.cam.draw_mesh_instanced_proc.m" + m, RenderCam(m, () =>
                Graphics.DrawMeshInstancedProcedural(m_Quad, 0, m_RawMat, bounds, 2, null, ShadowCastingMode.Off, false, 8, m_Cam)));
            Record("gfx.cam.render_mesh_primitives.m" + m, RenderCam(m, () =>
                Graphics.RenderMeshPrimitives(new RenderParams(m_RawMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, m_Quad, 0, 2)));
            Record("gfx.cam.draw_proc.m" + m, RenderCam(m, () =>
                Graphics.DrawProcedural(m_ProcMat, bounds, MeshTopology.Triangles, 6, 2, m_Cam, null, ShadowCastingMode.Off, false, 8)));
            Record("gfx.cam.draw_proc_idx16.m" + m, RenderCam(m, () =>
                Graphics.DrawProcedural(m_ProcMat, bounds, MeshTopology.Triangles, m_Idx16, 6, 2, m_Cam, null, ShadowCastingMode.Off, false, 8)));
            Record("gfx.cam.render_primitives.m" + m, RenderCam(m, () =>
                Graphics.RenderPrimitives(new RenderParams(m_ProcMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, MeshTopology.Triangles, 6, 2)));
            Record("gfx.cam.render_primitives_idx16.m" + m, RenderCam(m, () =>
                Graphics.RenderPrimitivesIndexed(new RenderParams(m_ProcMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, MeshTopology.Triangles, m_Idx16, 6, 0, 2)));
        }

        // Indirect Graphics camera draws under multiplier 3 (must remain excluded)
        Record("gfx.cam.indirect.draw_mesh_instanced.m3", RenderCam(3, () =>
            Graphics.DrawMeshInstancedIndirect(m_Quad, 0, m_RawMat, bounds, m_CbIndexedArgs, 0, null, ShadowCastingMode.Off, false, 8, m_Cam)));
        Record("gfx.cam.indirect.render_mesh.m3", RenderCam(3, () =>
            Graphics.RenderMeshIndirect(new RenderParams(m_RawMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, m_Quad, m_RpIndexedArgs, 1, 0)));
        Record("gfx.cam.indirect.draw_proc.m3", RenderCam(3, () =>
            Graphics.DrawProceduralIndirect(m_ProcMat, bounds, MeshTopology.Triangles, m_CbNonIndexedArgs, 0, m_Cam, null, ShadowCastingMode.Off, false, 8)));
        Record("gfx.cam.indirect.draw_proc_idx16.m3", RenderCam(3, () =>
            Graphics.DrawProceduralIndirect(m_ProcMat, bounds, MeshTopology.Triangles, m_Idx16, m_CbIndexedArgs, 0, m_Cam, null, ShadowCastingMode.Off, false, 8)));
        Record("gfx.cam.indirect.render_primitives.m3", RenderCam(3, () =>
            Graphics.RenderPrimitivesIndirect(new RenderParams(m_ProcMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, MeshTopology.Triangles, m_RpNonIndexedArgs, 1, 0)));
        Record("gfx.cam.indirect.render_primitives_idx16.m3", RenderCam(3, () =>
            Graphics.RenderPrimitivesIndexedIndirect(new RenderParams(m_ProcMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, MeshTopology.Triangles, m_Idx16, m_RpIndexedArgs, 1, 0)));

        // Scene MeshRenderer rendered by camera.Render() under persistent multiplier
        var go = new GameObject("SceneMeshRenderer") { layer = 8 };
        go.AddComponent<MeshFilter>().sharedMesh = m_Quad;
        var mr = go.AddComponent<MeshRenderer>();
        try
        {
            mr.sharedMaterial = m_RawMat;
            Record("gfx.cam.scene_renderer.raw.m1", RenderCam(1, () => { }));
            Record("gfx.cam.scene_renderer.raw.m2", RenderCam(2, () => { }));
            mr.sharedMaterial = m_InstOffMat;
            Record("gfx.cam.scene_renderer.inst_off.m1", RenderCam(1, () => { }));
            Record("gfx.cam.scene_renderer.inst_off.m2", RenderCam(2, () => { }));
        }
        finally
        {
            DestroyImmediate(go);
        }

        // Persistence across camera.Render() into a subsequent CommandBuffer
        SetMultiplier(2);
        m_Cam.Render();
        Record("persist.after_camera_render", RunCmd(c => c.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0), multiplier: null, reset: true));
    }

    void TestGraphicsImmediateDraws()
    {
        string RunImmediate(uint m, Action draw)
        {
            var prev = RenderTexture.active;
            RenderTexture.active = m_Rt;
            GL.Clear(false, true, Color.clear);
            SetMultiplier(m);
            RenderTexture.active = m_Rt;
            draw();
            SetMultiplier(1);
            RenderTexture.active = prev;
            return ReadRow(m_Rt);
        }

        foreach (uint m in new uint[] { 1, 2 })
        {
            Record("gfx.now.draw_mesh.m" + m, RunImmediate(m, () =>
            {
                m_RawMat.SetPass(0);
                Graphics.DrawMeshNow(m_Quad, Matrix4x4.identity, 0);
            }));
            Record("gfx.now.draw_proc.m" + m, RunImmediate(m, () =>
            {
                m_ProcMat.SetPass(0);
                Graphics.DrawProceduralNow(MeshTopology.Triangles, 6, 2);
            }));
            Record("gfx.now.draw_proc_idx16.m" + m, RunImmediate(m, () =>
            {
                m_ProcMat.SetPass(0);
                Graphics.DrawProceduralNow(MeshTopology.Triangles, m_Idx16, 6, 2);
            }));
        }

        Record("gfx.now.indirect.draw_proc.m3", RunImmediate(3, () =>
        {
            m_ProcMat.SetPass(0);
            Graphics.DrawProceduralIndirectNow(MeshTopology.Triangles, m_CbNonIndexedArgs, 0);
        }));
        Record("gfx.now.indirect.draw_proc_idx16.m3", RunImmediate(3, () =>
        {
            m_ProcMat.SetPass(0);
            Graphics.DrawProceduralIndirectNow(MeshTopology.Triangles, m_Idx16, m_CbIndexedArgs, 0);
        }));

        // Graphics.Blit under multiplier 1 and 3
        foreach (uint m in new uint[] { 1, 3 })
        {
            var prev = RenderTexture.active;
            RenderTexture.active = m_Rt;
            GL.Clear(false, true, Color.clear);
            SetMultiplier(m);
            Graphics.Blit(m_DummyTex, m_Rt, m_BlitMat, 0);
            SetMultiplier(1);
            RenderTexture.active = prev;
            Record("gfx.blit.m" + m, ReadRow(m_Rt));
        }
    }

    void TestZeroAndNegativeInstanceCounts()
    {
        var bounds = new Bounds(Vector3.zero, Vector3.one * 100f);

        void TryCam(string key, uint m, Action queue)
        {
            try
            {
                SetMultiplier(m);
                queue();
                m_Cam.Render();
                Record(key + ".ok", "true");
                Record(key, ReadRow(m_Rt));
            }
            catch (Exception ex)
            {
                Record(key + ".error", ex.GetType().Name + ": " + ex.Message);
            }
            finally
            {
                SetMultiplier(1);
            }
        }

        void TryNow(string key, uint m, Action draw)
        {
            var prev = RenderTexture.active;
            try
            {
                RenderTexture.active = m_Rt;
                GL.Clear(false, true, Color.clear);
                SetMultiplier(m);
                RenderTexture.active = m_Rt;
                draw();
                Record(key + ".ok", "true");
                Record(key, ReadRow(m_Rt));
            }
            catch (Exception ex)
            {
                Record(key + ".error", ex.GetType().Name + ": " + ex.Message);
            }
            finally
            {
                SetMultiplier(1);
                RenderTexture.active = prev;
            }
        }

        foreach (int c in new[] { 0, -1 })
        {
            string tag = c == 0 ? "c0" : "cm1";
            RunCmdTry("edge.cmd.draw_mesh_instanced_proc." + tag + ".m2", cb => cb.DrawMeshInstancedProcedural(m_Quad, 0, m_RawMat, 0, c), 2);
            if (c == 0)
            {
                RunCmdTry("edge.cmd.draw_proc." + tag + ".m2", cb => cb.DrawProcedural(Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, 6, c), 2);
                RunCmdTry("edge.cmd.draw_proc_idx16." + tag + ".m2", cb => cb.DrawProcedural(m_Idx16, Matrix4x4.identity, m_ProcMat, 0, MeshTopology.Triangles, 6, c), 2);
                TryNow("edge.gfx.now.draw_proc." + tag + ".m2", 2, () => { m_ProcMat.SetPass(0); Graphics.DrawProceduralNow(MeshTopology.Triangles, 6, c); });
                TryNow("edge.gfx.now.draw_proc_idx16." + tag + ".m2", 2, () => { m_ProcMat.SetPass(0); Graphics.DrawProceduralNow(MeshTopology.Triangles, m_Idx16, 6, c); });
            }
            bool vulkan = SystemInfo.graphicsDeviceType == GraphicsDeviceType.Vulkan;
            if (c >= 0 || !vulkan)
            {
                TryCam("edge.gfx.draw_proc." + tag + ".m2", 2, () => Graphics.DrawProcedural(m_ProcMat, bounds, MeshTopology.Triangles, 6, c, m_Cam, null, ShadowCastingMode.Off, false, 8));
                TryCam("edge.gfx.draw_proc_idx16." + tag + ".m2", 2, () => Graphics.DrawProcedural(m_ProcMat, bounds, MeshTopology.Triangles, m_Idx16, 6, c, m_Cam, null, ShadowCastingMode.Off, false, 8));
                TryCam("edge.gfx.render_primitives." + tag + ".m2", 2, () => Graphics.RenderPrimitives(new RenderParams(m_ProcMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, MeshTopology.Triangles, 6, c));
                TryCam("edge.gfx.render_primitives_idx16." + tag + ".m2", 2, () => Graphics.RenderPrimitivesIndexed(new RenderParams(m_ProcMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, MeshTopology.Triangles, m_Idx16, 6, 0, c));
            }
            TryCam("edge.gfx.draw_mesh_instanced_proc." + tag + ".m2", 2, () => Graphics.DrawMeshInstancedProcedural(m_Quad, 0, m_RawMat, bounds, c, null, ShadowCastingMode.Off, false, 8, m_Cam));
            if (c >= 0 || !vulkan)
                TryCam("edge.gfx.render_mesh_primitives." + tag + ".m2", 2, () => Graphics.RenderMeshPrimitives(new RenderParams(m_RawMat) { camera = m_Cam, layer = 8, worldBounds = bounds }, m_Quad, 0, c));
        }
    }

    void TestCameraAttachedCommandBuffer()
    {
        var go = new GameObject("CamEventRenderer") { layer = 8 };
        go.AddComponent<MeshFilter>().sharedMesh = m_Quad;
        go.AddComponent<MeshRenderer>().sharedMaterial = m_RawMat;
        var before = new CommandBuffer { name = "SetMult2" };
        before.SetInstanceMultiplier(2);
        try
        {
            m_Cam.AddCommandBuffer(CameraEvent.BeforeForwardOpaque, before);
            m_Cam.Render();
            Record("cam_event.before_opaque.scene_renderer", ReadRow(m_Rt));
            Record("cam_event.after_camera.cmd_persists", RunCmd(c => c.DrawMesh(m_Quad, Matrix4x4.identity, m_RawMat, 0, 0), multiplier: null, reset: true));
        }
        finally
        {
            m_Cam.RemoveCommandBuffer(CameraEvent.BeforeForwardOpaque, before);
            before.Dispose();
            DestroyImmediate(go);
        }
    }

    void Record(string key, string value)
    {
        m_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(value)).Append("}\n");
    }

    static string JsonStr(string s) =>
        "\"" + (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";
}
