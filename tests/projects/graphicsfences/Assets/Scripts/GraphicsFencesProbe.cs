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

    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<string> m_Logs = new List<string>();
    readonly List<UnityEngine.Object> m_Owned = new List<UnityEngine.Object>();
    readonly List<IDisposable> m_Disposables = new List<IDisposable>();

    T Own<T>(T obj) where T : UnityEngine.Object { m_Owned.Add(obj); return obj; }
    T Disp<T>(T obj) where T : IDisposable { m_Disposables.Add(obj); return obj; }

    void Record(string k, string v)
    {
        m_Out.Append("{\"k\":\"").Append(k).Append("\",\"v\":\"")
             .Append(v.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", ""))
             .Append("\"}\n");
    }

    void Try(string k, Action a)
    {
        try
        {
            a();
            Record(k + ".ok", "true");
        }
        catch (Exception ex)
        {
            Record(k + ".err", ex.GetType().Name + ": " + ex.Message);
        }
    }

    IEnumerator Start()
    {
        var outDir = Environment.GetEnvironmentVariable("GRAPHICS_FENCES_OUT");
        if (string.IsNullOrEmpty(outDir))
            outDir = Path.Combine(Application.temporaryCachePath, "graphicsfences");
        Directory.CreateDirectory(outDir);
        var outPath = Path.Combine(outDir, "values.jsonl");

        Application.LogCallback onLog = (cond, _, type) =>
        {
            if (type == LogType.Error || type == LogType.Exception || type == LogType.Assert || type == LogType.Warning)
                m_Logs.Add(type + ":" + cond);
        };
        Application.logMessageReceived += onLog;

        var rt = Own(new RenderTexture(16, 1, 0, RenderTextureFormat.ARGB32));
        rt.Create();
        // Prime an initial GPU command so Unity 6000.0.71f1 Vulkan has an active command buffer
        // before immediate Graphics.CreateGraphicsFence calls (no effect on Metal or OpenGL Core).
        using (var prime = new CommandBuffer { name = "Prime" })
        {
            prime.SetRenderTarget(rt);
            prime.ClearRenderTarget(false, true, Color.black);
            Graphics.ExecuteCommandBuffer(prime);
        }

        // 1. Device capabilities
        Record("cap.device", SystemInfo.graphicsDeviceType.ToString());
        Record("cap.supportsGraphicsFence", SystemInfo.supportsGraphicsFence.ToString());
        Record("cap.supportsAsyncCompute", SystemInfo.supportsAsyncCompute.ToString());

        // 2. Default / uncreated fence checks (passed + Graphics/CommandBuffer waits)
        Try("default.passed", () => Record("default.passed.val", default(GraphicsFence).passed.ToString()));
        Try("default.graphics.wait", () => Graphics.WaitOnAsyncGraphicsFence(default(GraphicsFence)));
        Try("default.graphics.wait.stage", () => Graphics.WaitOnAsyncGraphicsFence(default(GraphicsFence), SynchronisationStage.VertexProcessing));
        Try("default.cmd.wait", () => { using var c = new CommandBuffer(); c.WaitOnAsyncGraphicsFence(default(GraphicsFence)); });
        Try("default.cmd.wait.stage", () => { using var c = new CommandBuffer(); c.WaitOnAsyncGraphicsFence(default(GraphicsFence), SynchronisationStage.PixelProcessing); });
        Try("default.cmd.wait.flags", () => { using var c = new CommandBuffer(); c.WaitOnAsyncGraphicsFence(default(GraphicsFence), SynchronisationStageFlags.ComputeProcessing); });

        // 3. Stage flags edge values (0 and out-of-range bits are accepted without throwing)
        Try("stage.zero.graphics.cpu", () =>
        {
            var f = Graphics.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, (SynchronisationStageFlags)0);
            Record("stage.zero.graphics.cpu.f0", f.passed.ToString());
        });
        Try("stage.99.graphics.cpu", () =>
        {
            var f = Graphics.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, (SynchronisationStageFlags)99);
            Record("stage.99.graphics.cpu.f0", f.passed.ToString());
        });
        Try("stage.zero.cmd.async", () =>
        {
            using var c = new CommandBuffer();
            var f = c.CreateGraphicsFence(GraphicsFenceType.AsyncQueueSynchronisation, (SynchronisationStageFlags)0);
            c.WaitOnAsyncGraphicsFence(f, (SynchronisationStageFlags)0);
            Graphics.ExecuteCommandBuffer(c);
        });
        Try("stage.99.cmd.async", () =>
        {
            using var c = new CommandBuffer();
            var f = c.CreateAsyncGraphicsFence((SynchronisationStage)99);
            c.WaitOnAsyncGraphicsFence(f, (SynchronisationStage)99);
            Graphics.ExecuteCommandBuffer(c);
        });

        // 4. Waiting on a CPUSynchronisation fence (distinct Graphics vs CommandBuffer messages)
        var cpuImm = Graphics.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.AllGPUOperations);
        Try("wait.cpu.graphics", () => Graphics.WaitOnAsyncGraphicsFence(cpuImm));
        Try("wait.cpu.graphics.stage", () => Graphics.WaitOnAsyncGraphicsFence(cpuImm, SynchronisationStage.VertexProcessing));
        Try("wait.cpu.cmd", () => { using var c = new CommandBuffer(); c.WaitOnAsyncGraphicsFence(cpuImm); });
        Try("wait.cpu.cmd.stage", () => { using var c = new CommandBuffer(); c.WaitOnAsyncGraphicsFence(cpuImm, SynchronisationStage.PixelProcessing); });
        Try("wait.cpu.cmd.flags", () => { using var c = new CommandBuffer(); c.WaitOnAsyncGraphicsFence(cpuImm, SynchronisationStageFlags.AllGPUOperations); });

        // 5. Async queue fence passed query throws when supportsAsyncCompute is false
        var asyncImm = Graphics.CreateAsyncGraphicsFence();
        var asyncImmStage = Graphics.CreateAsyncGraphicsFence(SynchronisationStage.VertexProcessing);
        Try("async.imm.passed", () => Record("async.imm.passed.val", asyncImm.passed.ToString()));
        Try("async.imm.stage.passed", () => Record("async.imm.stage.passed.val", asyncImmStage.passed.ToString()));

        // 6. Disposed CommandBuffer validation
        Try("disposed.create", () =>
        {
            var c = new CommandBuffer();
            c.Release();
            c.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
        });
        Try("disposed.wait", () =>
        {
            var f = Graphics.CreateAsyncGraphicsFence();
            var c = new CommandBuffer();
            c.Release();
            c.WaitOnAsyncGraphicsFence(f);
        });

        // 7. CommandBuffer encoded sizes for fence commands
        {
            using var sz = new CommandBuffer();
            Record("size.empty", sz.sizeInBytes.ToString());
            var f1 = sz.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
            Record("size.create_cpu", sz.sizeInBytes.ToString());
            var f2 = sz.CreateGraphicsFence(GraphicsFenceType.AsyncQueueSynchronisation, SynchronisationStageFlags.ComputeProcessing);
            Record("size.create_async", sz.sizeInBytes.ToString());
            sz.WaitOnAsyncGraphicsFence(f2);
            Record("size.wait_default", sz.sizeInBytes.ToString());
            sz.WaitOnAsyncGraphicsFence(f2, SynchronisationStage.PixelProcessing);
            Record("size.wait_stage", sz.sizeInBytes.ToString());
            sz.WaitOnAsyncGraphicsFence(f2, SynchronisationStageFlags.AllGPUOperations);
            Record("size.wait_flags", sz.sizeInBytes.ToString());
        }

        // 8. Deprecated GPUFence no-op compatibility
#pragma warning disable CS0618
        Record("deprecated.gpufence.default.passed", default(GPUFence).passed.ToString());
        {
            using var c = new CommandBuffer();
            var gf = c.CreateGPUFence();
            var gf2 = c.CreateGPUFence(SynchronisationStage.VertexProcessing);
            Record("deprecated.cmd.create.passed", gf.passed + "," + gf2.passed);
            c.WaitOnGPUFence(gf);
            c.WaitOnGPUFence(gf2, SynchronisationStage.PixelProcessing);
            Record("deprecated.cmd.size", c.sizeInBytes.ToString());
        }
#pragma warning restore CS0618

        // 9. ExecuteCommandBufferAsync validation (null, missing AsyncCompute flag, valid flag)
        Try("exec_async.null", () => Graphics.ExecuteCommandBufferAsync(null, ComputeQueueType.Default));
        Try("exec_async.missing_flag", () =>
        {
            using var c = new CommandBuffer { name = "AsyncMissingFlag" };
            var f = c.CreateAsyncGraphicsFence();
            Graphics.ExecuteCommandBufferAsync(c, ComputeQueueType.Default);
        });
        Try("exec_async.with_flag", () =>
        {
            using var c = new CommandBuffer { name = "AsyncWithFlag" };
            c.SetExecutionFlags(CommandBufferExecutionFlags.AsyncCompute);
            var f = c.CreateAsyncGraphicsFence();
            Graphics.ExecuteCommandBufferAsync(c, ComputeQueueType.Default);
        });

        // 10. Frame-by-frame CPU fence completion across immediate, CommandBuffer, copy, clear, unexecuted, deferred, re-executed, and Camera-attached buffers
        var cmdExec = Disp(new CommandBuffer { name = "CpuExec" });
        cmdExec.SetRenderTarget(rt);
        cmdExec.ClearRenderTarget(false, true, new Color(0.25f, 0.5f, 0.75f, 1f));
        var cpuCmd = cmdExec.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
        var cpuCmdCopy = cpuCmd;
        Record("cpu.cmd.before_exec", cpuCmd.passed + "," + cpuCmdCopy.passed);
        Graphics.ExecuteCommandBuffer(cmdExec);
        Record("cpu.cmd.after_exec_f0", cpuCmd.passed + "," + cpuCmdCopy.passed);
        AsyncGPUReadback.Request(rt).WaitForCompletion();
        Record("cpu.cmd.after_readback_f0", cpuCmd.passed.ToString());

        var cpuImmVertex = Graphics.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.VertexProcessing);
        var cpuImmCompute = Graphics.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.ComputeProcessing);
        Record("cpu.imm.f0", cpuImm.passed + "," + cpuImmVertex.passed + "," + cpuImmCompute.passed);
        GL.Flush();
        Record("cpu.after_gl_flush_f0", cpuCmd.passed + "," + cpuImm.passed);

        var cmdUnexec = Disp(new CommandBuffer { name = "CpuUnexec" });
        var cpuUnexec = cmdUnexec.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
        Record("cpu.unexec.f0", cpuUnexec.passed.ToString());

        var cmdCleared = Disp(new CommandBuffer { name = "CpuCleared" });
        var cpuCleared = cmdCleared.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
        cmdCleared.Clear();
        Graphics.ExecuteCommandBuffer(cmdCleared);
        Record("cpu.cleared.f0", cpuCleared.passed.ToString());

        var cmdReexec = Disp(new CommandBuffer { name = "CpuReexec" });
        cmdReexec.SetRenderTarget(rt);
        cmdReexec.ClearRenderTarget(false, true, Color.blue);
        var cpuReexec = cmdReexec.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
        Graphics.ExecuteCommandBuffer(cmdReexec);
        Record("cpu.reexec.f0", cpuReexec.passed.ToString());

        var cmdDeferred = Disp(new CommandBuffer { name = "CpuDeferred" });
        cmdDeferred.SetRenderTarget(rt);
        cmdDeferred.ClearRenderTarget(false, true, Color.green);
        var cpuDeferred = cmdDeferred.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
        Record("cpu.deferred.f0", cpuDeferred.passed.ToString());

        var camGo = Own(new GameObject("FenceCam"));
        var cam = camGo.AddComponent<Camera>();
        cam.enabled = false;
        cam.targetTexture = rt;
        var camCmd = Disp(new CommandBuffer { name = "CamFence" });
        var cpuCam = camCmd.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
        cam.AddCommandBuffer(CameraEvent.AfterEverything, camCmd);
        Record("cpu.cam.before_render", cpuCam.passed.ToString());
        cam.Render();
        Record("cpu.cam.after_render_f0", cpuCam.passed.ToString());

        var cmdAsyncOwner = Disp(new CommandBuffer { name = "AsyncFrame0Owner" });
        var asyncCmdFrame0 = cmdAsyncOwner.CreateAsyncGraphicsFence();
        Graphics.ExecuteCommandBuffer(cmdAsyncOwner);

        // Frame 1
        yield return null;
        Record("f1.cpu.cmd", cpuCmd.passed + "," + cpuCmdCopy.passed);
        Record("f1.cpu.imm", cpuImm.passed + "," + cpuImmVertex.passed + "," + cpuImmCompute.passed);
        Record("f1.cpu.unexec", cpuUnexec.passed.ToString());
        Record("f1.cpu.cleared", cpuCleared.passed.ToString());
        Record("f1.cpu.cam", cpuCam.passed.ToString());

        Record("f1.cpu.deferred.before", cpuDeferred.passed.ToString());
        Graphics.ExecuteCommandBuffer(cmdDeferred);
        Record("f1.cpu.deferred.after", cpuDeferred.passed.ToString());

        Record("f1.cpu.reexec.before", cpuReexec.passed.ToString());
        Graphics.ExecuteCommandBuffer(cmdReexec);
        Record("f1.cpu.reexec.after", cpuReexec.passed.ToString());

        // Frame 2
        yield return null;
        Record("f2.cpu.cmd", cpuCmd.passed + "," + cpuCmdCopy.passed);
        Record("f2.cpu.imm", cpuImm.passed + "," + cpuImmVertex.passed + "," + cpuImmCompute.passed);
        Record("f2.cpu.unexec", cpuUnexec.passed.ToString());
        Record("f2.cpu.cleared", cpuCleared.passed.ToString());
        Record("f2.cpu.deferred", cpuDeferred.passed.ToString());
        Record("f2.cpu.reexec", cpuReexec.passed.ToString());
        Record("f2.cpu.cam", cpuCam.passed.ToString());

        // Waiting on an already-completed async fence from Frame 0 does not encode a command (sizeInBytes == 0)
        {
            using var cw = new CommandBuffer { name = "WaitOldCompleted" };
            cw.WaitOnAsyncGraphicsFence(asyncImm);
            Record("f2.wait_old_imm.size", cw.sizeInBytes.ToString());
            cw.WaitOnAsyncGraphicsFence(asyncCmdFrame0);
            Record("f2.wait_old_cmd.size", cw.sizeInBytes.ToString());
            Graphics.ExecuteCommandBuffer(cw);
        }
        Graphics.WaitOnAsyncGraphicsFence(asyncImm);
        Graphics.WaitOnAsyncGraphicsFence(asyncCmdFrame0);

        // 11. Compute -> Fragment -> Compute GPU readback ordering control with fences (two passes with distinct seeds)
        var cs = Resources.Load<ComputeShader>("FenceCompute");
        var mat = Own(new Material(Shader.Find("UnboundProbe/FenceSampleBuf")));
        var buf = Disp(new ComputeBuffer(16, 4));
        var outBuf = Disp(new ComputeBuffer(16, 4));
        int kWrite = cs.FindKernel("WritePattern");
        int kRead = cs.FindKernel("ReadAndTransform");

        for (int run = 0; run < 2; run++)
        {
            int seed = run == 0 ? 0x1230 : 0x5670;
            using var c = new CommandBuffer { name = "ComputeFragCompute_" + run };
            c.SetComputeIntParam(cs, "_Seed", seed);
            c.SetComputeBufferParam(cs, kWrite, "_Buf", buf);
            c.DispatchCompute(cs, kWrite, 1, 1, 1);
            var fComp = c.CreateGraphicsFence(GraphicsFenceType.AsyncQueueSynchronisation, SynchronisationStageFlags.ComputeProcessing);

            c.WaitOnAsyncGraphicsFence(fComp, SynchronisationStageFlags.PixelProcessing);
            c.SetRenderTarget(rt);
            c.ClearRenderTarget(false, true, Color.black);
            mat.SetBuffer("_InBuf", buf);
            c.DrawProcedural(Matrix4x4.identity, mat, 0, MeshTopology.Triangles, 3, 1);
            var fFrag = c.CreateGraphicsFence(GraphicsFenceType.AsyncQueueSynchronisation, SynchronisationStageFlags.PixelProcessing);

            c.WaitOnAsyncGraphicsFence(fFrag, SynchronisationStageFlags.ComputeProcessing);
            c.SetComputeTextureParam(cs, kRead, "_SrcTex", rt);
            c.SetComputeBufferParam(cs, kRead, "_OutBuf", outBuf);
            c.DispatchCompute(cs, kRead, 1, 1, 1);
            var fDone = c.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.ComputeProcessing);

            Graphics.ExecuteCommandBuffer(c);
            uint[] res = new uint[16];
            outBuf.GetData(res);
            Record("order.comp_frag_comp." + run, string.Join(",", Array.ConvertAll(res, x => x.ToString("x8"))));
            Record("order.fdone." + run + ".f0", fDone.passed.ToString());
            yield return null;
            Record("order.fdone." + run + ".f1", fDone.passed.ToString());
        }

        // 12. High-count fence batch (600 fences in one frame)
        var many = new GraphicsFence[600];
        for (int i = 0; i < many.Length; i++)
            many[i] = Graphics.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.AllGPUOperations);
        Record("many.f0", many[0].passed + "," + many[599].passed);
        yield return null;
        Record("many.f1", many[0].passed + "," + many[599].passed);

        // 13. Same-buffer create-then-wait (valid)
        Try("same_cb.create_then_wait", () =>
        {
            using var c = new CommandBuffer { name = "CreateThenWait" };
            var f = c.CreateAsyncGraphicsFence();
            c.WaitOnAsyncGraphicsFence(f);
            Graphics.ExecuteCommandBuffer(c);
        });

        // 14. Circular dependency detection: waiting on a fence before its creator runs in the same frame
        yield return null;
        var cmdLater = Disp(new CommandBuffer { name = "LaterExecA" });
        var fLater = cmdLater.CreateAsyncGraphicsFence();
        var cmdEarlier = Disp(new CommandBuffer { name = "EarlierWaitB" });
        cmdEarlier.WaitOnAsyncGraphicsFence(fLater);
        Try("deadlock.wait_before_exec.waiter", () => Graphics.ExecuteCommandBuffer(cmdEarlier));
        Try("deadlock.wait_before_exec.creator", () => Graphics.ExecuteCommandBuffer(cmdLater));

        yield return null;
        Try("deadlock.mutual_cycle", () =>
        {
            using var c1 = new CommandBuffer { name = "Cycle1" };
            using var c2 = new CommandBuffer { name = "Cycle2" };
            var f1 = c1.CreateAsyncGraphicsFence();
            var f2 = c2.CreateAsyncGraphicsFence();
            c1.WaitOnAsyncGraphicsFence(f2);
            c2.WaitOnAsyncGraphicsFence(f1);
            Graphics.ExecuteCommandBuffer(c1);
            Graphics.ExecuteCommandBuffer(c2);
        });

        // 15. Unexecuted and cleared async fence wait hang diagnostics logged at end of frame
        yield return null;
        var cmdClearedAsync = Disp(new CommandBuffer { name = "ClearedAsyncOwner" });
        var fClearedAsync = cmdClearedAsync.CreateAsyncGraphicsFence();
        cmdClearedAsync.Clear();
        Graphics.ExecuteCommandBuffer(cmdClearedAsync);
        Try("wait.cleared_async", () =>
        {
            using var cw = new CommandBuffer { name = "WaitOnCleared" };
            cw.WaitOnAsyncGraphicsFence(fClearedAsync);
            Graphics.ExecuteCommandBuffer(cw);
        });

        yield return null;
        var cmdUnexecGfx = Disp(new CommandBuffer { name = "UnexecForGfx" });
        var fUnexecGfx = cmdUnexecGfx.CreateAsyncGraphicsFence();
        Try("wait.unexec.gfx", () => Graphics.WaitOnAsyncGraphicsFence(fUnexecGfx));
        yield return null;

        cam.RemoveCommandBuffer(CameraEvent.AfterEverything, camCmd);

        Record("logs.count", m_Logs.Count.ToString());
        for (int i = 0; i < m_Logs.Count; i++)
            Record("logs." + i, m_Logs[i]);

        m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(outPath, m_Out.ToString());

        Application.logMessageReceived -= onLog;
        foreach (var d in m_Disposables) d.Dispose();
        foreach (var o in m_Owned) if (o != null) Destroy(o);

#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit(0);
#endif
    }
}
