using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using Unity.Profiling;
using Unity.Profiling.Editor;
using UnityEditor;
using UnityEditor.Profiling;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using UnityEngine.VFX;

public static class VfxProfRunner
{
    const string OutVar = "VFX_PROF_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
        else if (value is float f) text = f.ToString("R", CultureInfo.InvariantCulture);
        else text = value.ToString();
        s_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(text)).Append("}\n");
    }

    static string JsonStr(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        return sb.Append('"').ToString();
    }

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "null" : r.ToString(); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ERR:" + e.GetType().Name; }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    static bool IsExecuteMethod()
    {
        foreach (var arg in Environment.GetCommandLineArgs())
            if (arg == "-executeMethod") return true;
        return false;
    }

    [InitializeOnLoadMethod]
    static void AutoRun()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVar))) return;
        if (IsExecuteMethod()) return;
        Record();
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_Out.Clear();

        try
        {
            RecordVfxManagerAndEffect();
            RecordVfxExpressionMeshAndTexture();
            RecordProfilerModuleAndSelection();
            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            if (IsExecuteMethod()) EditorApplication.Exit(1);
            return;
        }

        if (IsExecuteMethod()) EditorApplication.Exit(0);
    }

    static void RecordVfxManagerAndEffect()
    {
        var mgrType = typeof(VFXManager);
        var maxCapProp = mgrType.GetProperty("maxCapacity", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        var batchLifeProp = mgrType.GetProperty("batchEmptyLifetime", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        var renderSceneProp = mgrType.GetProperty("renderInSceneView", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        var pipePathProp = mgrType.GetProperty("renderPipeSettingsPath", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);

        uint origCap = (uint)maxCapProp.GetValue(null);
        uint origLife = (uint)batchLifeProp.GetValue(null);
        bool origSceneView = (bool)renderSceneProp.GetValue(null);
        try
        {
            Emit("vfx.mgr.defaults", $"maxCap={origCap}|batchLife={origLife}|renderInSceneView={origSceneView}|pipePath={pipePathProp.GetValue(null)}");
            maxCapProp.SetValue(null, 50000u);
            batchLifeProp.SetValue(null, 120u);
            renderSceneProp.SetValue(null, !origSceneView);
            Emit("vfx.mgr.mut", $"maxCap={maxCapProp.GetValue(null)}|batchLife={batchLifeProp.GetValue(null)}|renderInSceneView={renderSceneProp.GetValue(null)}");
        }
        finally
        {
            maxCapProp.SetValue(null, origCap);
            batchLifeProp.SetValue(null, origLife);
            renderSceneProp.SetValue(null, origSceneView);
        }

        Emit("vfx.mgr.batchedNull", TryEval(() => VFXManager.GetBatchedEffectInfo(null)));
        var list = new List<VFXBatchedEffectInfo> { default(VFXBatchedEffectInfo) };
        VFXManager.GetBatchedEffectInfos(list);
        Emit("vfx.mgr.batchedList", list.Count);
        Emit("vfx.mgr.batchedListNull", TryEval(() => { VFXManager.GetBatchedEffectInfos(null); return "ok"; }));
        Emit("vfx.mgr.flush", TryEval(() => { VFXManager.FlushEmptyBatches(); return "ok"; }));

        var go = new GameObject("VfxProfGo");
        var vfx = go.AddComponent<VisualEffect>();
        try
        {
            var vt = typeof(VisualEffect);
            var reg = vt.GetMethod("RegisterForProfiling", BindingFlags.Instance | BindingFlags.NonPublic, null, Type.EmptyTypes, null);
            var unreg = vt.GetMethod("UnregisterForProfiling", BindingFlags.Instance | BindingFlags.NonPublic, null, Type.EmptyTypes, null);
            var isReg = vt.GetMethod("IsRegisteredForProfiling", BindingFlags.Instance | BindingFlags.NonPublic, null, Type.EmptyTypes, null);
            var recreate = vt.GetMethod("RecreateData", BindingFlags.Instance | BindingFlags.NonPublic, null, Type.EmptyTypes, null);
            var cpuSys = vt.GetMethod("GetCPUSystemMarkerName", BindingFlags.Instance | BindingFlags.NonPublic, null, new[] { typeof(string) }, null);
            var gpuTask = vt.GetMethod("GetGPUTaskMarkerName", BindingFlags.Instance | BindingFlags.NonPublic, null, new[] { typeof(string), typeof(int) }, null);
            var cpuEffInt = vt.GetMethod("GetCPUEffectMarkerName", BindingFlags.Instance | BindingFlags.NonPublic, null, new[] { typeof(int) }, null);

            bool beforeReg = (bool)isReg.Invoke(vfx, null);
            reg.Invoke(vfx, null);
            bool afterReg = (bool)isReg.Invoke(vfx, null);
            unreg.Invoke(vfx, null);
            bool afterUnreg = (bool)isReg.Invoke(vfx, null);
            reg.Invoke(vfx, null);
            bool afterReReg = (bool)isReg.Invoke(vfx, null);
            Emit("vfx.comp.prof", $"before={beforeReg}|afterReg={afterReg}|afterUnreg={afterUnreg}|afterReReg={afterReReg}");
            Emit("vfx.comp.recreate", TryEval(() => { recreate.Invoke(vfx, null); return "ok"; }));
            Emit("vfx.comp.markers", $"eff0={TryEval(() => cpuEffInt.Invoke(vfx, new object[] { 0 }))}|eff1={TryEval(() => cpuEffInt.Invoke(vfx, new object[] { 1 }))}|eff2={TryEval(() => cpuEffInt.Invoke(vfx, new object[] { 2 }))}|sys={TryEval(() => cpuSys.Invoke(vfx, new object[] { "SysA" }))}|gpu={TryEval(() => gpuTask.Invoke(vfx, new object[] { "SysA", 0 }))}");
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(go);
        }

        // VisualEffectUtility.renderBounds
        var utilType = typeof(EditorApplication).Assembly.GetType("UnityEditor.VFX.VisualEffectUtility");
        if (utilType == null)
        {
            foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                utilType = asm.GetType("UnityEditor.VFX.VisualEffectUtility");
                if (utilType != null) break;
            }
        }
        var renderBoundsProp = utilType?.GetProperty("renderBounds", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
        if (renderBoundsProp != null)
        {
            bool origRb = (bool)renderBoundsProp.GetValue(null);
            try
            {
                renderBoundsProp.SetValue(null, !origRb);
                bool flippedRb = (bool)renderBoundsProp.GetValue(null);
                Emit("vfx.util.renderBounds", $"orig={origRb}|flipped={flippedRb}");
            }
            finally
            {
                renderBoundsProp.SetValue(null, origRb);
            }
        }
    }

    static Type FindType(string fullName)
    {
        foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
        {
            var t = asm.GetType(fullName);
            if (t != null) return t;
        }
        return null;
    }

    static void RecordVfxExpressionMeshAndTexture()
    {
        var emType = FindType("UnityEditor.VFX.VFXExpressionMesh");
        var etType = FindType("UnityEditor.VFX.VFXExpressionTexture");
        Emit("vfx.expr.typesFound", $"{emType != null}|{etType != null}");
        if (emType == null || etType == null) return;

        MethodInfo M(Type t, string n) => t.GetMethod(n, BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);

        var mesh = new Mesh();
        mesh.vertices = new[] { new Vector3(1f, 2f, 3f), new Vector3(4f, 5f, 6f), new Vector3(7f, 8f, 9f) };
        mesh.normals = new[] { Vector3.up, Vector3.right, Vector3.forward };
        mesh.uv = new[] { new Vector2(0.25f, 0.75f), new Vector2(0.5f, 1f), new Vector2(0f, 0f) };
        mesh.colors = new[] { new Color(0.2f, 0.4f, 0.6f, 0.8f), Color.white, Color.black };
        mesh.triangles = new[] { 0, 2, 1 };

        try
        {
            uint vCount = (uint)M(emType, "GetVertexCount").Invoke(null, new object[] { mesh });
            uint iFmt = (uint)M(emType, "GetIndexFormat").Invoke(null, new object[] { mesh });
            uint iCount = (uint)M(emType, "GetIndexCount").Invoke(null, new object[] { mesh });
            uint idx0 = (uint)M(emType, "GetIndex").Invoke(null, new object[] { mesh, 0u, iFmt });
            uint idx1 = (uint)M(emType, "GetIndex").Invoke(null, new object[] { mesh, 1u, iFmt });
            uint idx2 = (uint)M(emType, "GetIndex").Invoke(null, new object[] { mesh, 2u, iFmt });
            Emit("vfx.expr.mesh.basic", $"vCount={vCount}|iFmt={iFmt}|iCount={iCount}|idx={idx0},{idx1},{idx2}");

            // Channel 0 = Position, 1 = Normal, 3 = Color, 4 = TexCoord0
            uint posStride = (uint)M(emType, "GetVertexStride").Invoke(null, new object[] { mesh, 0u });
            uint posOff = (uint)M(emType, "GetChannelOffset").Invoke(null, new object[] { mesh, 0u });
            uint posInfos = (uint)M(emType, "GetChannelInfos").Invoke(null, new object[] { mesh, 0u });
            uint nrmOff = (uint)M(emType, "GetChannelOffset").Invoke(null, new object[] { mesh, 1u });
            uint nrmInfos = (uint)M(emType, "GetChannelInfos").Invoke(null, new object[] { mesh, 1u });
            uint colOff = (uint)M(emType, "GetChannelOffset").Invoke(null, new object[] { mesh, 3u });
            uint colInfos = (uint)M(emType, "GetChannelInfos").Invoke(null, new object[] { mesh, 3u });
            uint uvOff = (uint)M(emType, "GetChannelOffset").Invoke(null, new object[] { mesh, 4u });
            uint uvInfos = (uint)M(emType, "GetChannelInfos").Invoke(null, new object[] { mesh, 4u });
            uint missingInfos = (uint)M(emType, "GetChannelInfos").Invoke(null, new object[] { mesh, 7u });
            Emit("vfx.expr.mesh.channels", $"stride={posStride}|pos={posOff}:{posInfos}|nrm={nrmOff}:{nrmInfos}|col={colOff}:{colInfos}|uv={uvOff}:{uvInfos}|miss={missingInfos}");

            var f1 = (float)M(emType, "GetFloat").Invoke(null, new object[] { mesh, posStride * 1u + posOff, posInfos });
            var p1 = (Vector3)M(emType, "GetFloat3").Invoke(null, new object[] { mesh, posStride * 1u + posOff, posInfos });
            var f4 = (Vector4)M(emType, "GetFloat4").Invoke(null, new object[] { mesh, posStride * 0u + colOff, colInfos });
            var uv0 = (Vector2)M(emType, "GetFloat2").Invoke(null, new object[] { mesh, posStride * 0u + uvOff, uvInfos });
            var c0 = (Vector4)M(emType, "GetColor").Invoke(null, new object[] { mesh, posStride * 0u + colOff, colInfos });
            Emit("vfx.expr.mesh.read", $"p1={p1.x},{p1.y},{p1.z}|uv0={uv0.x},{uv0.y}|c0={Mathf.Round(c0.x * 100f)},{Mathf.Round(c0.y * 100f)},{Mathf.Round(c0.z * 100f)},{Mathf.Round(c0.w * 100f)}");
            Emit("vfx.expr.mesh.readExtra", $"f1={f1}|f4={Mathf.Round(f4.x * 100f)},{Mathf.Round(f4.y * 100f)},{Mathf.Round(f4.z * 100f)},{Mathf.Round(f4.w * 100f)}");

            // Null mesh
            Emit("vfx.expr.mesh.null", $"vCount={TryEval(() => M(emType, "GetVertexCount").Invoke(null, new object[] { null }))}|iCount={TryEval(() => M(emType, "GetIndexCount").Invoke(null, new object[] { null }))}");
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(mesh);
        }

        // Texture format
        var texRgba = new Texture2D(2, 2, TextureFormat.RGBA32, false);
        var texFloat = new Texture2D(2, 2, TextureFormat.RGBAFloat, false);
        var tex3d = new Texture3D(2, 2, 2, TextureFormat.RGBA32, false);
        var texCube = new Cubemap(2, TextureFormat.RGBA32, false);
        var tex2dArr = new Texture2DArray(2, 2, 2, TextureFormat.RGBA32, false);
        var texCubeArr = new CubemapArray(2, 2, TextureFormat.RGBA32, false);
        var texDestroyed = new Texture2D(2, 2, TextureFormat.RGBA32, false);
        UnityEngine.Object.DestroyImmediate(texDestroyed);
        var rtUnorm = new RenderTexture(4, 4, 0, GraphicsFormat.R8G8B8A8_UNorm);
        var rtSnorm = new RenderTexture(4, 4, 0, GraphicsFormat.R8G8B8A8_SNorm);
        var rtDepth = new RenderTexture(4, 4, 24, GraphicsFormat.None);
        try
        {
            uint fmtRgba = (uint)M(etType, "GetTextureFormat").Invoke(null, new object[] { texRgba });
            uint fmtFloat = (uint)M(etType, "GetTextureFormat").Invoke(null, new object[] { texFloat });
            Emit("vfx.expr.tex.fmt", $"rgba32={fmtRgba}|rgbaFloat={fmtFloat}|null={TryEval(() => M(etType, "GetTextureFormat").Invoke(null, new object[] { null }))}");
            Emit("vfx.expr.tex.extra", $"t3d={TryEval(() => M(etType, "GetTextureFormat").Invoke(null, new object[] { tex3d }))}|cube={TryEval(() => M(etType, "GetTextureFormat").Invoke(null, new object[] { texCube }))}|t2da={TryEval(() => M(etType, "GetTextureFormat").Invoke(null, new object[] { tex2dArr }))}|cubea={TryEval(() => M(etType, "GetTextureFormat").Invoke(null, new object[] { texCubeArr }))}|destroyed={TryEval(() => M(etType, "GetTextureFormat").Invoke(null, new object[] { texDestroyed }))}|rtUnorm={TryEval(() => M(etType, "GetTextureFormat").Invoke(null, new object[] { rtUnorm }))}|rtSnorm={TryEval(() => M(etType, "GetTextureFormat").Invoke(null, new object[] { rtSnorm }))}|rtDepth={TryEval(() => M(etType, "GetTextureFormat").Invoke(null, new object[] { rtDepth }))}");
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(texRgba);
            UnityEngine.Object.DestroyImmediate(texFloat);
            UnityEngine.Object.DestroyImmediate(tex3d);
            UnityEngine.Object.DestroyImmediate(texCube);
            UnityEngine.Object.DestroyImmediate(tex2dArr);
            UnityEngine.Object.DestroyImmediate(texCubeArr);
            UnityEngine.Object.DestroyImmediate(rtUnorm);
            UnityEngine.Object.DestroyImmediate(rtSnorm);
            UnityEngine.Object.DestroyImmediate(rtDepth);
        }
    }

    static void RecordProfilerModuleAndSelection()
    {
        var c1 = new ProfilerCounterDescriptor("MyCounter", "Scripts");
        var c2 = new ProfilerCounterDescriptor("DrawCalls", ProfilerCategory.Render);
        Emit("prof.counter", $"c1={c1.Name}:{c1.CategoryName}:{c1}|c2={c2.Name}:{c2.CategoryName}");

        var attrDef = new ProfilerModuleMetadataAttribute("Default Module");
        var attr = new ProfilerModuleMetadataAttribute("Custom Module") { IconPath = "Icons/Test.png" };
        Emit("prof.attr", $"name={attr.DisplayName}|icon={attr.IconPath}");
        var locCtor = typeof(ProfilerModuleMetadataAttribute).GetConstructor(BindingFlags.Instance | BindingFlags.NonPublic, null, new[] { typeof(string), typeof(Type) }, null);
        Emit("prof.attr.def", $"defIcon={attrDef.IconPath}|badType={TryEval(() => locCtor.Invoke(new object[] { "Key", typeof(object) }))}|nullType={TryEval(() => locCtor.Invoke(new object[] { "Key", null }))}");

        var sel1 = new ProfilerTimeSampleSelection(5, "Main Group", "Main Thread", 1234UL, 7, "MySample");
        Emit("prof.sel1", $"frame={sel1.frameIndex}|grp={sel1.threadGroupName}|thr={sel1.threadName}|tid={sel1.threadId}|idx={sel1.rawSampleIndex}|cnt={sel1.rawSampleIndices.Count}|name={sel1.sampleDisplayName}|depth={sel1.markerPathDepth}");

        var sel2 = new ProfilerTimeSampleSelection(9, "", "Worker 0", 99UL, new[] { 3, 5, 8 }, "BatchSample");
        Emit("prof.sel2", $"frame={sel2.frameIndex}|idx={sel2.rawSampleIndex}|cnt={sel2.rawSampleIndices.Count}|indices={string.Join(",", sel2.rawSampleIndices)}|name={sel2.sampleDisplayName}");

        var selCopy = new ProfilerTimeSampleSelection(sel2);
        Emit("prof.selCopy", $"frame={selCopy.frameIndex}|idx={selCopy.rawSampleIndex}|cnt={selCopy.rawSampleIndices.Count}|name={selCopy.sampleDisplayName}");
        Emit("prof.selInvalid", $"nullList={TryEval(() => new ProfilerTimeSampleSelection(0, "", "Main", 0, (IList<int>)null))}|emptyList={TryEval(() => new ProfilerTimeSampleSelection(0, "", "Main", 0, Array.Empty<int>()))}|nullCopy={TryEval(() => new ProfilerTimeSampleSelection(null))}");

        var selNullGrp = new ProfilerTimeSampleSelection(5, null, "Main Thread", 0UL, 0);
        Emit("prof.sel.extra", $"grp={(selNullGrp.threadGroupName == null ? "<null>" : selNullGrp.threadGroupName)}|mPathNull={selNullGrp.markerNamePath == null}|negFrame={TryEval(() => new ProfilerTimeSampleSelection(-1, "", "Main", 0UL, 0))}|nullThr={TryEval(() => new ProfilerTimeSampleSelection(0, "", null, 0UL, 0))}|emptyThr={TryEval(() => new ProfilerTimeSampleSelection(0, "", "", 0UL, 0))}|negIdx={TryEval(() => new ProfilerTimeSampleSelection(0, "", "Main", 0UL, new[] { -1 }))}");
    }
}
