#if UNITY_EDITOR
#pragma warning disable 612, 618
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using Unity.Collections;
using UnityEditor;
using UnityEditor.Rendering;
using UnityEditor.Rendering.Analytics;
using UnityEngine;
using UnityEngine.Analytics;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using Object = UnityEngine.Object;

public sealed class HdrReadbackSrpProbe : MonoBehaviour
{
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    const BindingFlags AnyInst = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

    readonly List<string> m_Lines = new List<string>();
    string m_Directory;
    bool m_SawLayout;
    bool m_GuiCaptured;
    bool m_AsyncDone;
    bool m_Finished;

    Material m_Mat;
    MaterialEditor m_MatEditor;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("HDR_READBACK_SRP_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var go = new GameObject("HdrReadbackSrpProbe");
        var probe = go.AddComponent<HdrReadbackSrpProbe>();
        probe.m_Directory = directory;
        probe.RecordNonGui();
        probe.CreateGuiObjects();
    }

    void Start()
    {
        if (!string.IsNullOrEmpty(m_Directory)) RunAsyncReadbacks();
    }

    static string Esc(string s) =>
        s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");

    static string FmtRect(Rect r) =>
        string.Format(Inv, "{0:0.##},{1:0.##},{2:0.##},{3:0.##}", r.x, r.y, r.width, r.height);

    static string FmtColor(Color c) =>
        string.Format(Inv, "{0:0.###},{1:0.###},{2:0.###},{3:0.###}", c.r, c.g, c.b, c.a);

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "null" : r.ToString(); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ERR:" + e.GetType().Name; }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    void Record(string key, object value)
    {
        string jsonVal = value switch
        {
            null => "null",
            bool b => b ? "true" : "false",
            int i => i.ToString(Inv),
            float f => float.IsNaN(f) ? "\"NaN\"" : float.IsPositiveInfinity(f) ? "\"Inf\"" : float.IsNegativeInfinity(f) ? "\"-Inf\"" : f.ToString("R", Inv),
            Rect r => "\"" + FmtRect(r) + "\"",
            Color c => "\"" + FmtColor(c) + "\"",
            string s => "\"" + Esc(s) + "\"",
            _ => "\"" + Esc(value.ToString()) + "\"",
        };
        m_Lines.Add("{\"k\":\"" + Esc(key) + "\",\"v\":" + jsonVal + "}");
    }

    void CreateGuiObjects()
    {
        var shader = Shader.Find("Sprites/Default") ?? Shader.Find("Standard") ?? Shader.Find("Hidden/InternalErrorShader");
        m_Mat = new Material(shader) { name = "HdrProbeMat" };
        m_MatEditor = Editor.CreateEditor(m_Mat) as MaterialEditor;
    }

    void RecordNonGui()
    {
        // 1. ColorPickerHDRConfig
        var cfg = new ColorPickerHDRConfig(0.125f, 99f, -10f, 10f);
        Record("hdrconfig.fields",
            string.Format(Inv, "{0}|{1}|{2}|{3}", cfg.minBrightness, cfg.maxBrightness, cfg.minExposureValue, cfg.maxExposureValue));

        // 2. ShaderSnippetData & ShaderCompilerData defaults
        var snippet = default(ShaderSnippetData);
        Record("shader.snippet.default",
            $"st={(int)snippet.shaderType}|pt={(int)snippet.passType}|pn={(snippet.passName ?? "<null>")}|pass={snippet.pass.SubshaderIndex}:{snippet.pass.PassIndex}");

        var compiler = default(ShaderCompilerData);
        Record("shader.compiler.default",
            $"req={(long)compiler.shaderRequirements}|tier={(int)compiler.graphicsTier}|plat={(int)compiler.shaderCompilerPlatform}|bt={(int)compiler.buildTarget}|kw={compiler.shaderKeywordSet.GetShaderKeywords().Length}");

        // 2b. PlatformKeywordSet
        var pks = default(PlatformKeywordSet);
        bool b0 = pks.IsEnabled(BuiltinShaderDefine.UNITY_ENABLE_REFLECTION_BUFFERS);
        pks.Enable(BuiltinShaderDefine.UNITY_ENABLE_REFLECTION_BUFFERS);
        pks.Enable(BuiltinShaderDefine.UNITY_NO_DXT5nm);
        bool b1 = pks.IsEnabled(BuiltinShaderDefine.UNITY_ENABLE_REFLECTION_BUFFERS);
        bool b2 = pks.IsEnabled(BuiltinShaderDefine.UNITY_NO_DXT5nm);
        bool bOther = pks.IsEnabled(BuiltinShaderDefine.UNITY_NO_RGBM);
        pks.Disable(BuiltinShaderDefine.UNITY_ENABLE_REFLECTION_BUFFERS);
        bool b3 = pks.IsEnabled(BuiltinShaderDefine.UNITY_ENABLE_REFLECTION_BUFFERS);
        bool b4 = pks.IsEnabled(BuiltinShaderDefine.UNITY_NO_DXT5nm);
        Record("shader.platformKeywordSet",
            $"b0={b0}|b1={b1}|b2={b2}|other={bOther}|b3={b3}|b4={b4}");

        // 2c. PlatformKeywordSet defines 31 and 32 (measures 32-bit shift truncation / sign-extension)
        var pks31 = default(PlatformKeywordSet);
        pks31.Enable(BuiltinShaderDefine.SHADER_API_GLES30);
        bool g30On30 = pks31.IsEnabled(BuiltinShaderDefine.SHADER_API_GLES30);
        bool g30On0 = pks31.IsEnabled(BuiltinShaderDefine.UNITY_NO_DXT5nm);
        var pks32 = default(PlatformKeywordSet);
        pks32.Enable(BuiltinShaderDefine.SHADER_API_GLES31);
        bool g31On31 = pks32.IsEnabled(BuiltinShaderDefine.SHADER_API_GLES31);
        bool g31On0 = pks32.IsEnabled(BuiltinShaderDefine.UNITY_NO_DXT5nm);
        Record("shader.platformKeywordSet.highDefines",
            $"g30On30={g30On30}|g30On0={g30On0}|g31On31={g31On31}|g31On0={g31On0}");

        // 3. GraphicsToolLifetimeAnalytic & GraphicsToolUsageAnalytic
        Record("analytic.lifetime.ctor", TryEval(() => { var _ = new GraphicsToolLifetimeAnalytic(); return "ok"; }));
        Record("analytic.lifetime.openClose", TryEval(() =>
        {
            GraphicsToolLifetimeAnalytic.WindowOpened<EditorWindow>();
            // Repeat open preserves first metadata without throwing
            GraphicsToolLifetimeAnalytic.WindowOpened<EditorWindow>();
            GraphicsToolLifetimeAnalytic.WindowClosed<EditorWindow>();
            // Second close without open should not throw
            GraphicsToolLifetimeAnalytic.WindowClosed<EditorWindow>();
            return "ok";
        }));
        Record("analytic.usage.ctor", TryEval(() => { var _ = new GraphicsToolUsageAnalytic(); return "ok"; }));
        Record("analytic.usage.action", TryEval(() =>
        {
            GraphicsToolUsageAnalytic.ActionPerformed<EditorWindow>("click", new[] { "ctx1", "ctx2" });
            GraphicsToolUsageAnalytic.ActionPerformed<EditorWindow>(null, null);
            GraphicsToolUsageAnalytic.ActionPerformed<EditorWindow>("", null);
            return "ok";
        }));

        // Nested Analytic.TryGatherData + JSON payload schema + null-metadata control
        var lifeAnalyticType = typeof(GraphicsToolLifetimeAnalytic).GetNestedType("Analytic", BindingFlags.Public | BindingFlags.NonPublic);
        var lifeMetaType = typeof(GraphicsToolLifetimeAnalytic).GetNestedType("WindowOpenedMetadata", BindingFlags.Public | BindingFlags.NonPublic);
        if (lifeAnalyticType != null && lifeMetaType != null)
        {
            Record("analytic.lifetime.nullMeta", TryEval(() =>
            {
                var emptyMeta = Activator.CreateInstance(lifeMetaType);
                Activator.CreateInstance(lifeAnalyticType, new[] { emptyMeta });
                return "ok";
            }));

            var meta = Activator.CreateInstance(lifeMetaType);
            lifeMetaType.GetField("editorWindowType", AnyInst)?.SetValue(meta, typeof(EditorWindow));
            lifeMetaType.GetField("openEditorWindows", AnyInst)?.SetValue(meta, new List<string> { "ProbeCustomWindow" });
            lifeMetaType.GetField("openedTime", AnyInst)?.SetValue(meta, DateTime.Now - TimeSpan.FromSeconds(5));
            var a = (IAnalytic)Activator.CreateInstance(lifeAnalyticType, new[] { meta });
            bool ok = a.TryGatherData(out var data, out var err);
            var attr = lifeAnalyticType.GetCustomAttribute<AnalyticInfoAttribute>();
            string json = data != null ? JsonUtility.ToJson(data) : "<null>";
            bool hasWinId = json.Contains("\"window_id\":\"EditorWindow\"");
            bool hasSec = json.Contains("\"seconds_opened\":5");
            bool hasOther = json.Contains("\"other_open_windows\":") && json.Contains("\"ProbeCustomWindow\"");
            Record("analytic.lifetime.gather",
                $"ok={ok}|dataNull={data == null}|errNull={err == null}|ev={(attr?.eventName ?? "<none>")}|vk={(attr?.vendorKey ?? "<none>")}|ver={attr?.version}|winId={hasWinId}|sec5={hasSec}|other={hasOther}");
        }

        var usageAnalyticDef = typeof(GraphicsToolUsageAnalytic).GetNestedType("Analytic`1", BindingFlags.Public | BindingFlags.NonPublic);
        if (usageAnalyticDef != null)
        {
            var usageAnalyticType = usageAnalyticDef.MakeGenericType(typeof(EditorWindow));
            var a = (IAnalytic)Activator.CreateInstance(usageAnalyticType, new object[] { "act", new[] { "c1" } });
            bool ok = a.TryGatherData(out var data, out var err);
            var attr = usageAnalyticType.GetCustomAttribute<AnalyticInfoAttribute>();
            string json = data != null ? JsonUtility.ToJson(data) : "<null>";
            Record("analytic.usage.gather",
                $"ok={ok}|dataNull={data == null}|errNull={err == null}|ev={(attr?.eventName ?? "<none>")}|vk={(attr?.vendorKey ?? "<none>")}|ver={attr?.version}|json={json}");
        }
    }

    static string FmtUints(NativeArray<uint> a, int count)
    {
        var sb = new StringBuilder();
        for (int i = 0; i < count; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append(a[i].ToString(Inv));
        }
        return sb.ToString();
    }

    static string FmtBytes(NativeArray<byte> a, int count)
    {
        var sb = new StringBuilder();
        for (int i = 0; i < count; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append(a[i].ToString(Inv));
        }
        return sb.ToString();
    }

    async void RunAsyncReadbacks()
    {
        var words = new uint[] { 10u, 20u, 30u, 40u };
        var compute = new ComputeBuffer(4, 4);
        var graphics = new GraphicsBuffer(GraphicsBuffer.Target.Structured, 4, 4);
        compute.SetData(words);
        graphics.SetData(words);

        var tex = new Texture2D(2, 1, TextureFormat.RGBA32, false, true);
        tex.SetPixels32(new[] { new Color32(11, 22, 33, 44), new Color32(55, 66, 77, 88) });
        tex.Apply();

        try
        {
            // 1. ComputeBuffer full & range (NativeArray & NativeSlice)
            {
                var dst = new NativeArray<uint>(4, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, compute);
                    Record("readback.array.compute", $"done={req.done}|err={req.hasError}|data={FmtUints(dst, 4)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<uint>(4, Allocator.Persistent);
                try
                {
                    var slice = new NativeSlice<uint>(dst, 1, 2);
                    var req = await AsyncGPUReadback.RequestIntoNativeSliceAsync(ref slice, compute, 8, 4);
                    Record("readback.slice.compute.range", $"done={req.done}|err={req.hasError}|data={FmtUints(dst, 4)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<uint>(4, Allocator.Persistent);
                try
                {
                    var slice = new NativeSlice<uint>(dst);
                    var req = await AsyncGPUReadback.RequestIntoNativeSliceAsync(ref slice, compute);
                    Record("readback.slice.compute", $"done={req.done}|err={req.hasError}|data={FmtUints(dst, 4)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<uint>(2, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, compute, 8, 8);
                    Record("readback.array.compute.range", $"done={req.done}|err={req.hasError}|data={FmtUints(dst, 2)}");
                }
                finally { dst.Dispose(); }
            }

            // 2. GraphicsBuffer full & range
            {
                var dst = new NativeArray<uint>(4, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, graphics);
                    Record("readback.array.graphics", $"done={req.done}|err={req.hasError}|data={FmtUints(dst, 4)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<uint>(2, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, graphics, 8, 4);
                    Record("readback.array.graphics.range", $"done={req.done}|err={req.hasError}|data={FmtUints(dst, 2)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<uint>(4, Allocator.Persistent);
                try
                {
                    var slice = new NativeSlice<uint>(dst);
                    var req = await AsyncGPUReadback.RequestIntoNativeSliceAsync(ref slice, graphics);
                    Record("readback.slice.graphics", $"done={req.done}|err={req.hasError}|data={FmtUints(dst, 4)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<uint>(2, Allocator.Persistent);
                try
                {
                    var slice = new NativeSlice<uint>(dst);
                    var req = await AsyncGPUReadback.RequestIntoNativeSliceAsync(ref slice, graphics, 8, 8);
                    Record("readback.slice.graphics.range", $"done={req.done}|err={req.hasError}|data={FmtUints(dst, 2)}");
                }
                finally { dst.Dispose(); }
            }

            // 3. Texture2D default mip, TextureFormat, GraphicsFormat, region TextureFormat, region GraphicsFormat
            {
                var dst = new NativeArray<byte>(8, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, tex);
                    Record("readback.array.tex", $"done={req.done}|err={req.hasError}|data={FmtBytes(dst, 8)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<byte>(8, Allocator.Persistent);
                try
                {
                    var slice = new NativeSlice<byte>(dst);
                    var req = await AsyncGPUReadback.RequestIntoNativeSliceAsync(ref slice, tex);
                    Record("readback.slice.tex", $"done={req.done}|err={req.hasError}|data={FmtBytes(dst, 8)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<byte>(8, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, tex, 0, TextureFormat.RGBA32);
                    Record("readback.array.tex.fmt", $"done={req.done}|err={req.hasError}|data={FmtBytes(dst, 8)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<byte>(8, Allocator.Persistent);
                try
                {
                    var slice = new NativeSlice<byte>(dst);
                    var req = await AsyncGPUReadback.RequestIntoNativeSliceAsync(ref slice, tex, 0, TextureFormat.RGBA32);
                    Record("readback.slice.tex.fmt", $"done={req.done}|err={req.hasError}|data={FmtBytes(dst, 8)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<byte>(8, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, tex, 0, GraphicsFormat.R8G8B8A8_UNorm);
                    Record("readback.array.tex.gfmt", $"done={req.done}|err={req.hasError}|data={FmtBytes(dst, 8)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<byte>(8, Allocator.Persistent);
                try
                {
                    var slice = new NativeSlice<byte>(dst);
                    var req = await AsyncGPUReadback.RequestIntoNativeSliceAsync(ref slice, tex, 0, GraphicsFormat.R8G8B8A8_UNorm);
                    Record("readback.slice.tex.gfmt", $"done={req.done}|err={req.hasError}|data={FmtBytes(dst, 8)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<byte>(4, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, tex, 0, 1, 1, 0, 1, 0, 1, TextureFormat.RGBA32);
                    Record("readback.array.tex.regFmt", $"done={req.done}|err={req.hasError}|data={FmtBytes(dst, 4)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<byte>(4, Allocator.Persistent);
                try
                {
                    var slice = new NativeSlice<byte>(dst);
                    var req = await AsyncGPUReadback.RequestIntoNativeSliceAsync(ref slice, tex, 0, 1, 1, 0, 1, 0, 1, TextureFormat.RGBA32);
                    Record("readback.slice.tex.regFmt", $"done={req.done}|err={req.hasError}|data={FmtBytes(dst, 4)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<byte>(4, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, tex, 0, 1, 1, 0, 1, 0, 1, GraphicsFormat.R8G8B8A8_UNorm);
                    Record("readback.array.tex.regGfmt", $"done={req.done}|err={req.hasError}|data={FmtBytes(dst, 4)}");
                }
                finally { dst.Dispose(); }
            }
            {
                var dst = new NativeArray<byte>(4, Allocator.Persistent);
                try
                {
                    var slice = new NativeSlice<byte>(dst);
                    var req = await AsyncGPUReadback.RequestIntoNativeSliceAsync(ref slice, tex, 0, 1, 1, 0, 1, 0, 1, GraphicsFormat.R8G8B8A8_UNorm);
                    Record("readback.slice.tex.regGfmt", $"done={req.done}|err={req.hasError}|data={FmtBytes(dst, 4)}");
                }
                finally { dst.Dispose(); }
            }

            // 4. Error controls
            {
                var dst = new NativeArray<uint>(4, Allocator.Persistent);
                try
                {
                    string nullRes;
                    try
                    {
                        var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, (ComputeBuffer)null);
                        nullRes = $"done={req.done}|err={req.hasError}";
                    }
                    catch (Exception e) { nullRes = "ERR:" + e.GetType().Name; }
                    Record("readback.err.nullBuf", nullRes);
                }
                finally { dst.Dispose(); }
            }
            {
                var small = new NativeArray<uint>(1, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref small, compute);
                    Record("readback.err.tooSmallArray", $"done={req.done}|err={req.hasError}");
                }
                finally { small.Dispose(); }
            }
            {
                var small = new NativeArray<uint>(1, Allocator.Persistent);
                try
                {
                    var slice = new NativeSlice<uint>(small);
                    var req = await AsyncGPUReadback.RequestIntoNativeSliceAsync(ref slice, compute);
                    Record("readback.err.tooSmallSlice", $"done={req.done}|err={req.hasError}");
                }
                finally { small.Dispose(); }
            }
            {
                var dst = new NativeArray<uint>(4, Allocator.Persistent);
                try
                {
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dst, compute, 20, 0);
                    Record("readback.err.badRange", $"done={req.done}|err={req.hasError}");
                }
                finally { dst.Dispose(); }
            }
            {
                // Cancel before GPU completion: canceling the Awaitable must not log an exception when the readback finishes.
                var dstCancel = new NativeArray<uint>(4, Allocator.Persistent);
                var dstFollow = new NativeArray<uint>(4, Allocator.Persistent);
                string cancelLog = "none";
                Application.LogCallback cb = (msg, st, t) =>
                {
                    if ((t == LogType.Exception || t == LogType.Error) && cancelLog == "none")
                        cancelLog = msg;
                };
                Application.logMessageReceived += cb;
                try
                {
                    var canceledAw = AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dstCancel, compute);
                    canceledAw.Cancel();
                    // Await a second readback so at least one readback update completes after cancellation.
                    var req = await AsyncGPUReadback.RequestIntoNativeArrayAsync(ref dstFollow, compute);
                    Record("readback.array.cancelBeforeComplete", $"log={cancelLog}|followDone={req.done}|followErr={req.hasError}");
                }
                finally
                {
                    Application.logMessageReceived -= cb;
                    dstCancel.Dispose();
                    dstFollow.Dispose();
                }
            }
        }
        catch (Exception e)
        {
            Record("readback.fatal", e.GetType().Name + ":" + e.Message);
        }
        finally
        {
            compute.Dispose();
            graphics.Dispose();
            Destroy(tex);
            m_AsyncDone = true;
            TryFinish();
        }
    }

    void OnGUI()
    {
        if (m_GuiCaptured || string.IsNullOrEmpty(m_Directory)) return;
        bool isLayout = Event.current.type == EventType.Layout;
        bool isRepaint = Event.current.type == EventType.Repaint;
        if (!isLayout && !isRepaint) return;
        if (isLayout) m_SawLayout = true;
        bool capture = isRepaint && m_SawLayout;

        void Rec(string k, object v) { if (capture) Record(k, v); }

        GUILayout.BeginArea(new Rect(10f, 10f, 440f, 700f));

        var cfg = new ColorPickerHDRConfig(0f, 99f, 0.01f, 3f);
        var inColor = new Color(1.5f, 0.25f, 0.5f, 0.75f);

        Color cGui = EditorGUI.ColorField(new Rect(0f, 0f, 200f, 18f), new GUIContent("GUIHDR"), inColor, true, true, true, cfg);
        Color cGuiNull = EditorGUI.ColorField(new Rect(0f, 20f, 200f, 18f), new GUIContent("GUIHDRNull"), inColor, false, false, true, null);
        Rec("gui.colorField.hdrConfig", cGui);
        Rec("gui.colorField.nullConfig", cGuiNull);

        Rect beforeLayout = GUILayoutUtility.GetRect(1f, 1f);
        Color cLayout = EditorGUILayout.ColorField(new GUIContent("LayoutHDR"), inColor, true, true, true, cfg, GUILayout.Height(40f));
        Rect afterLayout = GUILayoutUtility.GetRect(1f, 1f);
        Rec("gui.layoutColorField.color", cLayout);
        Rec("gui.layoutColorField.yDelta", afterLayout.y - beforeLayout.yMax);

        var props = MaterialEditor.GetMaterialProperties(new Object[] { m_Mat });
        MaterialProperty texProp = null, colorProp = null, floatProp = null;
        foreach (var p in props)
        {
            if (texProp == null && p.type == MaterialProperty.PropType.Texture) texProp = p;
            if (colorProp == null && p.type == MaterialProperty.PropType.Color) colorProp = p;
            if (floatProp == null && (p.type == MaterialProperty.PropType.Float || p.type == MaterialProperty.PropType.Range)) floatProp = p;
        }
        if (texProp != null && colorProp != null)
        {
            Rect r4 = m_MatEditor.TexturePropertyWithHDRColor(new GUIContent("HDR4"), texProp, colorProp, true);
            Rect r5 = m_MatEditor.TexturePropertyWithHDRColor(new GUIContent("HDR5"), texProp, colorProp, cfg, true);
            Rec("gui.matHdr.sameSize", Math.Abs(r4.width - r5.width) < 0.01f && Math.Abs(r4.height - r5.height) < 0.01f);
            Rec("gui.matHdr.r5", r5);
        }
        if (texProp != null && floatProp != null)
        {
            if (capture)
            {
                string err = null;
                Application.LogCallback cb = (msg, st, t) => { if (t == LogType.Error && err == null) err = msg; };
                Application.logMessageReceived += cb;
                m_MatEditor.TexturePropertyWithHDRColor(new GUIContent("HDRBad5"), texProp, floatProp, cfg, false);
                Application.logMessageReceived -= cb;
                Rec("gui.matHdr.bad5Error", err ?? "<none>");
            }
            else
            {
                m_MatEditor.TexturePropertyWithHDRColor(new GUIContent("HDRBad5"), texProp, floatProp, cfg, false);
            }
        }

        GUILayout.EndArea();

        if (capture)
        {
            m_GuiCaptured = true;
            Object.DestroyImmediate(m_MatEditor);
            Object.DestroyImmediate(m_Mat);
            TryFinish();
        }
    }

    void TryFinish()
    {
        if (m_Finished || !m_GuiCaptured || !m_AsyncDone) return;
        m_Finished = true;
        m_Lines.Sort(StringComparer.Ordinal);
        Record("complete", true);
        Directory.CreateDirectory(m_Directory);
        File.WriteAllLines(Path.Combine(m_Directory, "values.jsonl"), m_Lines, new UTF8Encoding(false));
        EditorApplication.Exit(0);
    }
}
#endif
