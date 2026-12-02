using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

/// <summary>
/// Measures Unity 6000.0.71f1 Editor behaviour for MonoImporter (SetExecutionOrder,
/// SetDefaultReferences, GetDefaultReference, GetDefaultReferencesInternal, SetIcon, GetIcon)
/// and ShaderImporter (GetShader, SetDefaultTextures, GetDefaultTexture,
/// SetNonModifiableTextures, GetNonModifiableTexture), including .meta persistence.
/// </summary>
public sealed class MonoShaderPostprocessTracker : AssetPostprocessor
{
    internal static readonly List<string> Imported = new List<string>();

    static void OnPostprocessAllAssets(string[] importedAssets, string[] deletedAssets, string[] movedAssets, string[] movedFromAssetPaths)
    {
        if (importedAssets != null) Imported.AddRange(importedAssets);
    }
}

public static class MonoShaderImportersProbe
{
    static readonly MethodInfo s_GetDefaultRefOut = typeof(MonoImporter).GetMethod(
        "GetDefaultReference",
        BindingFlags.NonPublic | BindingFlags.Public | BindingFlags.Instance,
        null,
        new[] { typeof(string), typeof(int).MakeByRefType() },
        null);

    static readonly MethodInfo s_GetDefaultRefsInternal = typeof(MonoImporter).GetMethod(
        "GetDefaultReferencesInternal",
        BindingFlags.NonPublic | BindingFlags.Public | BindingFlags.Static,
        null,
        new[] { typeof(MonoScript), typeof(List<string>), typeof(List<Object>) },
        null);

    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    public static void Record()
    {
        var outDir = Environment.GetEnvironmentVariable("MONO_SHADER_IMPORTERS_OUT");
        if (string.IsNullOrEmpty(outDir)) return;

        var rows = new List<(string Key, object Value)>();
        void Add(string k, object v) => rows.Add((k, v));

        var capturedLogs = new List<string>();
        Application.LogCallback logCb = (condition, _, type) =>
            capturedLogs.Add(type + ":" + (condition ?? "").Replace('\r', ' ').Replace('\n', ' '));

        string TryCall(Func<string> fn)
        {
            capturedLogs.Clear();
            Application.logMessageReceived += logCb;
            string res;
            try { res = "result=" + (fn() ?? "<null>"); }
            catch (TargetInvocationException tie) when (tie.InnerException != null)
            {
                var e = tie.InnerException;
                res = "throws=" + e.GetType().Name + ":" + (e.Message ?? "").Replace('\r', ' ').Replace('\n', ' ');
            }
            catch (Exception e)
            {
                res = "throws=" + e.GetType().Name + ":" + (e.Message ?? "").Replace('\r', ' ').Replace('\n', ' ');
            }
            finally { Application.logMessageReceived -= logCb; }
            string logs = capturedLogs.Count == 0 ? "<none>" : string.Join(";", capturedLogs);
            return res + "|logs=" + logs;
        }

        string DescribeObj(Object o) => o == null ? "<null>" : o.GetType().FullName + ":" + o.name;

        string ReadMetaLines(string assetPath, params string[] keys)
        {
            var lines = File.ReadAllLines(assetPath + ".meta");
            var picked = new List<string>();
            for (int i = 0; i < lines.Length; i++)
            {
                string line = lines[i];
                bool match = false;
                for (int k = 0; k < keys.Length; k++)
                {
                    if (line.TrimStart().StartsWith(keys[k] + ":", StringComparison.Ordinal))
                    {
                        match = true;
                        break;
                    }
                }
                if (!match) continue;
                picked.Add(line.TrimEnd('\r'));
                // Include YAML sequence items immediately following this key
                while (i + 1 < lines.Length && lines[i + 1].StartsWith("  - ", StringComparison.Ordinal))
                {
                    i++;
                    picked.Add(lines[i].TrimEnd('\r'));
                }
            }
            return string.Join("|", picked);
        }

        (Object Obj, int InstanceId) CallGetDefaultRefOut(MonoImporter imp, string name)
        {
            var args = new object[] { name, -12345 };
            var obj = (Object)s_GetDefaultRefOut.Invoke(imp, args);
            return (obj, (int)args[1]);
        }

        string CallGetDefaultRefsInternal(MonoScript script, List<string> names, List<Object> targets)
        {
            s_GetDefaultRefsInternal.Invoke(null, new object[] { script, names, targets });
            if (names == null || targets == null) return "ok";
            var parts = new List<string>();
            int n = Math.Max(names.Count, targets.Count);
            for (int i = 0; i < n; i++)
            {
                string nm = i < names.Count ? (names[i] ?? "<null>") : "<oob>";
                string tg = i < targets.Count ? DescribeObj(targets[i]) : "<oob>";
                parts.Add(nm + "=" + tg);
            }
            return string.Join(",", parts);
        }

        var tex1 = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Tex.png");
        var tex2 = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Tex2.png");
        var secTex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Sec.png");
        var mat = AssetDatabase.LoadAssetAtPath<Material>("Assets/Deps/Mat.mat");
        var runtimeTex = new Texture2D(2, 2) { name = "RuntimeTex" };
        var runtimeGo = new GameObject("RuntimeGo");

        try
        {
            // ============================================================
            // 1. MonoImporter: initial preset reads
            // ============================================================
            var presetPath = "Assets/Scripts/OrderPreset.cs";
            var presetScript = AssetDatabase.LoadAssetAtPath<MonoScript>(presetPath);
            var presetImp = (MonoImporter)AssetImporter.GetAtPath(presetPath);

            Add("mono.preset.order", MonoImporter.GetExecutionOrder(presetScript));
            Add("mono.preset.icon", TryCall(() => DescribeObj(presetImp.GetIcon()) + "|same=" + ReferenceEquals(presetImp.GetIcon(), tex2)));
            Add("mono.preset.refTex", TryCall(() =>
            {
                var o = presetImp.GetDefaultReference("presetTex");
                var (o2, id) = CallGetDefaultRefOut(presetImp, "presetTex");
                return DescribeObj(o) + "|same=" + ReferenceEquals(o, tex1) + "|outSame=" + ReferenceEquals(o2, tex1) + "|idMatch=" + (id == tex1.GetInstanceID());
            }));
            Add("mono.preset.refMat", TryCall(() =>
            {
                var (o2, id) = CallGetDefaultRefOut(presetImp, "presetMat");
                return DescribeObj(o2) + "|same=" + ReferenceEquals(o2, mat) + "|idMatch=" + (id == mat.GetInstanceID());
            }));
            Add("mono.preset.refMissing", TryCall(() =>
            {
                var (o2, id) = CallGetDefaultRefOut(presetImp, "nope");
                return DescribeObj(o2) + "|id=" + id;
            }));
            Add("mono.preset.refNullName", TryCall(() =>
            {
                var (o2, id) = CallGetDefaultRefOut(presetImp, null);
                return DescribeObj(o2) + "|id=" + id;
            }));
            Add("mono.preset.refEmptyName", TryCall(() =>
            {
                var (o2, id) = CallGetDefaultRefOut(presetImp, "");
                return DescribeObj(o2) + "|id=" + id;
            }));
            Add("mono.preset.refsInternal", TryCall(() =>
            {
                var names = new List<string> { "preexisting" };
                var targets = new List<Object> { secTex };
                return CallGetDefaultRefsInternal(presetScript, names, targets);
            }));
            Add("mono.refsInternal.nullScript", TryCall(() =>
                CallGetDefaultRefsInternal(null, new List<string>(), new List<Object>())));
            Add("mono.refsInternal.nullNames", TryCall(() =>
                CallGetDefaultRefsInternal(presetScript, null, new List<Object>())));
            Add("mono.refsInternal.nullTargets", TryCall(() =>
                CallGetDefaultRefsInternal(presetScript, new List<string>(), null)));

            // ============================================================
            // 2. MonoImporter.SetExecutionOrder
            // ============================================================
            var defPath = "Assets/Scripts/OrderDefault.cs";
            var defScript = AssetDatabase.LoadAssetAtPath<MonoScript>(defPath);
            var defImp = (MonoImporter)AssetImporter.GetAtPath(defPath);
            var plainPath = "Assets/Scripts/PlainNonBehaviour.cs";
            var plainScript = AssetDatabase.LoadAssetAtPath<MonoScript>(plainPath);

            Add("mono.order.initial", MonoImporter.GetExecutionOrder(defScript));
            Add("mono.order.setNull", TryCall(() => { MonoImporter.SetExecutionOrder(null, 10); return "ok"; }));
            Add("mono.order.set123", TryCall(() =>
            {
                MonoImporter.SetExecutionOrder(defScript, 123);
                return "now=" + MonoImporter.GetExecutionOrder(defScript) + "|meta=" + ReadMetaLines(defPath, "executionOrder");
            }));
            Add("mono.order.setNeg32000", TryCall(() =>
            {
                MonoImporter.SetExecutionOrder(defScript, -32000);
                return "now=" + MonoImporter.GetExecutionOrder(defScript) + "|meta=" + ReadMetaLines(defPath, "executionOrder");
            }));
            Add("mono.order.setOutOfRangeHigh", TryCall(() =>
            {
                MonoImporter.SetExecutionOrder(defScript, 50000);
                return "now=" + MonoImporter.GetExecutionOrder(defScript) + "|meta=" + ReadMetaLines(defPath, "executionOrder");
            }));
            Add("mono.order.setOutOfRangeLow", TryCall(() =>
            {
                MonoImporter.SetExecutionOrder(defScript, -50000);
                return "now=" + MonoImporter.GetExecutionOrder(defScript) + "|meta=" + ReadMetaLines(defPath, "executionOrder");
            }));
            Add("mono.order.setZero", TryCall(() =>
            {
                MonoImporter.SetExecutionOrder(defScript, 0);
                return "now=" + MonoImporter.GetExecutionOrder(defScript) + "|meta=" + ReadMetaLines(defPath, "executionOrder");
            }));
            Add("mono.order.setPlainNonBehaviour", TryCall(() =>
            {
                MonoImporter.SetExecutionOrder(plainScript, 77);
                return "now=" + MonoImporter.GetExecutionOrder(plainScript) + "|meta=" + ReadMetaLines(plainPath, "executionOrder");
            }));

            // ============================================================
            // 3. MonoImporter.SetIcon / GetIcon
            // ============================================================
            defImp = (MonoImporter)AssetImporter.GetAtPath(defPath);
            Add("mono.icon.initial", TryCall(() => DescribeObj(defImp.GetIcon())));
            Add("mono.icon.setTex1", TryCall(() =>
            {
                defImp.SetIcon(tex1);
                string before = DescribeObj(defImp.GetIcon()) + "|metaBefore=" + ReadMetaLines(defPath, "icon");
                defImp.SaveAndReimport();
                var fresh = (MonoImporter)AssetImporter.GetAtPath(defPath);
                return before + "|after=" + DescribeObj(fresh.GetIcon()) + "|same=" + ReferenceEquals(fresh.GetIcon(), tex1) + "|metaAfter=" + ReadMetaLines(defPath, "icon");
            }));
            Add("mono.icon.setRuntime", TryCall(() =>
            {
                var fresh = (MonoImporter)AssetImporter.GetAtPath(defPath);
                fresh.SetIcon(runtimeTex);
                string before = DescribeObj(fresh.GetIcon());
                fresh.SaveAndReimport();
                var after = (MonoImporter)AssetImporter.GetAtPath(defPath);
                return "before=" + before + "|after=" + DescribeObj(after.GetIcon()) + "|metaAfter=" + ReadMetaLines(defPath, "icon");
            }));
            Add("mono.icon.clearNull", TryCall(() =>
            {
                var fresh = (MonoImporter)AssetImporter.GetAtPath(defPath);
                fresh.SetIcon(null);
                string before = DescribeObj(fresh.GetIcon());
                fresh.SaveAndReimport();
                var after = (MonoImporter)AssetImporter.GetAtPath(defPath);
                return "before=" + before + "|after=" + DescribeObj(after.GetIcon()) + "|metaAfter=" + ReadMetaLines(defPath, "icon");
            }));

            // ============================================================
            // 4. MonoImporter.SetDefaultReferences / GetDefaultReference
            // ============================================================
            Add("mono.refs.setBasic", TryCall(() =>
            {
                var fresh = (MonoImporter)AssetImporter.GetAtPath(defPath);
                fresh.SetDefaultReferences(new[] { "tex", "mat" }, new Object[] { tex1, mat });
                string before = DescribeObj(fresh.GetDefaultReference("tex")) + "," + DescribeObj(fresh.GetDefaultReference("mat"))
                    + "|metaBefore=" + ReadMetaLines(defPath, "defaultReferences");
                fresh.SaveAndReimport();
                var after = (MonoImporter)AssetImporter.GetAtPath(defPath);
                var names = new List<string>();
                var targets = new List<Object>();
                string internalList = CallGetDefaultRefsInternal(defScript, names, targets);
                return before
                    + "|after=" + DescribeObj(after.GetDefaultReference("tex")) + "," + DescribeObj(after.GetDefaultReference("mat"))
                    + "|internal=" + internalList
                    + "|metaAfter=" + ReadMetaLines(defPath, "defaultReferences");
            }));
            Add("mono.refs.setNullTargetAndRuntime", TryCall(() =>
            {
                var fresh = (MonoImporter)AssetImporter.GetAtPath(defPath);
                fresh.SetDefaultReferences(new[] { "nullRef", "rtRef", "goodRef" }, new Object[] { null, runtimeGo, tex2 });
                fresh.SaveAndReimport();
                var after = (MonoImporter)AssetImporter.GetAtPath(defPath);
                var (oNull, idNull) = CallGetDefaultRefOut(after, "nullRef");
                var (oRt, idRt) = CallGetDefaultRefOut(after, "rtRef");
                var (oGood, idGood) = CallGetDefaultRefOut(after, "goodRef");
                return "null=" + DescribeObj(oNull) + ":" + idNull
                    + "|rt=" + DescribeObj(oRt) + ":" + (idRt != 0)
                    + "|good=" + DescribeObj(oGood) + ":" + (idGood == tex2.GetInstanceID())
                    + "|meta=" + ReadMetaLines(defPath, "defaultReferences");
            }));
            Add("mono.refs.setDuplicates", TryCall(() =>
            {
                var fresh = (MonoImporter)AssetImporter.GetAtPath(defPath);
                fresh.SetDefaultReferences(new[] { "dup", "dup" }, new Object[] { tex1, tex2 });
                fresh.SaveAndReimport();
                var after = (MonoImporter)AssetImporter.GetAtPath(defPath);
                return "get=" + DescribeObj(after.GetDefaultReference("dup")) + "|meta=" + ReadMetaLines(defPath, "defaultReferences");
            }));
            Add("mono.refs.setNullArrays", TryCall(() =>
            {
                var fresh = (MonoImporter)AssetImporter.GetAtPath(defPath);
                fresh.SetDefaultReferences(null, null);
                return "afterNull=" + DescribeObj(fresh.GetDefaultReference("dup"));
            }));
            Add("mono.refs.clearEmpty", TryCall(() =>
            {
                var fresh = (MonoImporter)AssetImporter.GetAtPath(defPath);
                fresh.SetDefaultReferences(Array.Empty<string>(), Array.Empty<Object>());
                fresh.SaveAndReimport();
                var after = (MonoImporter)AssetImporter.GetAtPath(defPath);
                var names = new List<string>();
                var targets = new List<Object>();
                return "internal=" + CallGetDefaultRefsInternal(defScript, names, targets) + "|meta=" + ReadMetaLines(defPath, "defaultReferences");
            }));

            // ============================================================
            // 5. ShaderImporter: preset reads & GetShader
            // ============================================================
            var customShaderPath = "Assets/Deps/Custom.shader";
            var customShader = AssetDatabase.LoadAssetAtPath<Shader>(customShaderPath);
            var customShaderImp = (ShaderImporter)AssetImporter.GetAtPath(customShaderPath);

            Add("shader.custom.getShader", TryCall(() =>
            {
                var s = customShaderImp.GetShader();
                return DescribeObj(s) + "|same=" + ReferenceEquals(s, customShader);
            }));
            Add("shader.custom.defaultOther", TryCall(() =>
            {
                var t = customShaderImp.GetDefaultTexture("_Other");
                return DescribeObj(t) + "|same=" + ReferenceEquals(t, tex1);
            }));
            Add("shader.custom.defaultMissing", TryCall(() => DescribeObj(customShaderImp.GetDefaultTexture("_Missing"))));
            Add("shader.custom.defaultNullName", TryCall(() => DescribeObj(customShaderImp.GetDefaultTexture(null))));
            Add("shader.custom.defaultEmptyName", TryCall(() => DescribeObj(customShaderImp.GetDefaultTexture(""))));
            Add("shader.custom.nonModLocked", TryCall(() =>
            {
                var t = customShaderImp.GetNonModifiableTexture("_Locked");
                return DescribeObj(t) + "|same=" + ReferenceEquals(t, tex2);
            }));
            Add("shader.custom.nonModMissing", TryCall(() => DescribeObj(customShaderImp.GetNonModifiableTexture("_Other"))));
            Add("shader.custom.nonModNullName", TryCall(() => DescribeObj(customShaderImp.GetNonModifiableTexture(null))));

            // ============================================================
            // 6. ShaderImporter: SetDefaultTextures / SetNonModifiableTextures
            // ============================================================
            var blankPath = "Assets/Shaders/Blank.shader";
            var blankShader = AssetDatabase.LoadAssetAtPath<Shader>(blankPath);
            var blankImp = (ShaderImporter)AssetImporter.GetAtPath(blankPath);

            Add("shader.blank.getShader", TryCall(() =>
                DescribeObj(blankImp.GetShader()) + "|same=" + ReferenceEquals(blankImp.GetShader(), blankShader)));
            Add("shader.blank.initial", TryCall(() =>
                DescribeObj(blankImp.GetDefaultTexture("_MainTex")) + "|" + DescribeObj(blankImp.GetNonModifiableTexture("_LockedTex"))));

            Add("shader.blank.setBasic", TryCall(() =>
            {
                blankImp.SetDefaultTextures(new[] { "_MainTex", "_SecondTex" }, new Texture[] { tex1, secTex });
                blankImp.SetNonModifiableTextures(new[] { "_LockedTex" }, new Texture[] { tex2 });
                string before = DescribeObj(blankImp.GetDefaultTexture("_MainTex"))
                    + "," + DescribeObj(blankImp.GetDefaultTexture("_SecondTex"))
                    + "," + DescribeObj(blankImp.GetNonModifiableTexture("_LockedTex"))
                    + "|metaBefore=" + ReadMetaLines(blankPath, "defaultTextures", "nonModifiableTextures");
                blankImp.SaveAndReimport();
                var after = (ShaderImporter)AssetImporter.GetAtPath(blankPath);
                var reloadedShader = after.GetShader();
                var testMat = new Material(reloadedShader);
                string matInfo = "matMain=" + DescribeObj(testMat.GetTexture("_MainTex"))
                    + "|matSecond=" + DescribeObj(testMat.GetTexture("_SecondTex"))
                    + "|matLocked=" + DescribeObj(testMat.GetTexture("_LockedTex"));
                Object.DestroyImmediate(testMat);
                return before
                    + "|after=" + DescribeObj(after.GetDefaultTexture("_MainTex"))
                    + "," + DescribeObj(after.GetDefaultTexture("_SecondTex"))
                    + "," + DescribeObj(after.GetNonModifiableTexture("_LockedTex"))
                    + "|" + matInfo
                    + "|metaAfter=" + ReadMetaLines(blankPath, "defaultTextures", "nonModifiableTextures");
            }));

            Add("shader.blank.setNullAndRuntime", TryCall(() =>
            {
                var fresh = (ShaderImporter)AssetImporter.GetAtPath(blankPath);
                fresh.SetDefaultTextures(new[] { "_NullTex", "_RtTex", "_MainTex" }, new Texture[] { null, runtimeTex, tex1 });
                fresh.SetNonModifiableTextures(new[] { "_NullLock", "_RtLock", "_LockedTex" }, new Texture[] { null, runtimeTex, tex2 });
                fresh.SaveAndReimport();
                var after = (ShaderImporter)AssetImporter.GetAtPath(blankPath);
                return "def=" + DescribeObj(after.GetDefaultTexture("_NullTex"))
                    + "," + DescribeObj(after.GetDefaultTexture("_RtTex"))
                    + "," + DescribeObj(after.GetDefaultTexture("_MainTex"))
                    + "|nm=" + DescribeObj(after.GetNonModifiableTexture("_NullLock"))
                    + "," + DescribeObj(after.GetNonModifiableTexture("_RtLock"))
                    + "," + DescribeObj(after.GetNonModifiableTexture("_LockedTex"))
                    + "|meta=" + ReadMetaLines(blankPath, "defaultTextures", "nonModifiableTextures");
            }));

            Add("shader.blank.setDuplicates", TryCall(() =>
            {
                var fresh = (ShaderImporter)AssetImporter.GetAtPath(blankPath);
                fresh.SetDefaultTextures(new[] { "_MainTex", "_MainTex" }, new Texture[] { tex1, tex2 });
                fresh.SaveAndReimport();
                var after = (ShaderImporter)AssetImporter.GetAtPath(blankPath);
                return "get=" + DescribeObj(after.GetDefaultTexture("_MainTex")) + "|meta=" + ReadMetaLines(blankPath, "defaultTextures");
            }));

            Add("shader.blank.setDefNullArrays", TryCall(() =>
            {
                var fresh = (ShaderImporter)AssetImporter.GetAtPath(blankPath);
                fresh.SetDefaultTextures(null, null);
                return "afterNull=" + DescribeObj(fresh.GetDefaultTexture("_MainTex"));
            }));
            Add("shader.blank.setNonModNullArrays", TryCall(() =>
            {
                var fresh = (ShaderImporter)AssetImporter.GetAtPath(blankPath);
                fresh.SetNonModifiableTextures(null, null);
                return "afterNull=" + DescribeObj(fresh.GetNonModifiableTexture("_LockedTex"));
            }));
            Add("shader.blank.clearEmpty", TryCall(() =>
            {
                var fresh = (ShaderImporter)AssetImporter.GetAtPath(blankPath);
                fresh.SetDefaultTextures(Array.Empty<string>(), Array.Empty<Texture>());
                fresh.SetNonModifiableTextures(Array.Empty<string>(), Array.Empty<Texture>());
                fresh.SaveAndReimport();
                var after = (ShaderImporter)AssetImporter.GetAtPath(blankPath);
                return "def=" + DescribeObj(after.GetDefaultTexture("_MainTex"))
                    + "|nm=" + DescribeObj(after.GetNonModifiableTexture("_LockedTex"))
                    + "|meta=" + ReadMetaLines(blankPath, "defaultTextures", "nonModifiableTextures");
            }));

            // ============================================================
            // 6. Built-in reference type & SetExecutionOrder staged edits / reimport
            // ============================================================
            Add("mono.refs.builtin", TryCall(() =>
            {
                var builtinMat = AssetDatabase.GetBuiltinExtraResource<Material>("Default-Material.mat");
                var fresh = (MonoImporter)AssetImporter.GetAtPath(defPath);
                fresh.SetDefaultReferences(new[] { "builtin" }, new Object[] { builtinMat });
                fresh.SaveAndReimport();
                var after = (MonoImporter)AssetImporter.GetAtPath(defPath);
                return "after=" + DescribeObj(after.GetDefaultReference("builtin"))
                    + "|metaAfter=" + ReadMetaLines(defPath, "defaultReferences");
            }));

            Add("mono.order.stagedEdits", TryCall(() =>
            {
                var imp = (MonoImporter)AssetImporter.GetAtPath(defPath);
                imp.SetIcon(tex1);
                imp.SetDefaultReferences(new[] { "staged" }, new Object[] { secTex });
                MonoShaderPostprocessTracker.Imported.Clear();
                MonoImporter.SetExecutionOrder(defScript, 55);
                var fresh = (MonoImporter)AssetImporter.GetAtPath(defPath);
                return "reimported=" + MonoShaderPostprocessTracker.Imported.Contains(defPath)
                    + "|impIcon=" + DescribeObj(imp.GetIcon())
                    + "|impRef=" + DescribeObj(imp.GetDefaultReference("staged"))
                    + "|freshIcon=" + DescribeObj(fresh.GetIcon())
                    + "|freshRef=" + DescribeObj(fresh.GetDefaultReference("staged"))
                    + "|meta=" + ReadMetaLines(defPath, "executionOrder", "icon", "defaultReferences");
            }));
        }
        finally
        {
            if (runtimeTex != null) Object.DestroyImmediate(runtimeTex);
            if (runtimeGo != null) Object.DestroyImmediate(runtimeGo);
        }

        Directory.CreateDirectory(outDir);
        var sb = new StringBuilder();
        foreach (var (k, v) in rows)
            sb.Append("{\"k\":").Append(Json(k)).Append(",\"v\":").Append(JsonValue(v)).Append("}\n");
        sb.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(outDir, "values.jsonl"), sb.ToString());
    }

    static string JsonValue(object v) => v switch
    {
        null => "null",
        bool b => b ? "true" : "false",
        int i => i.ToString(System.Globalization.CultureInfo.InvariantCulture),
        long l => l.ToString(System.Globalization.CultureInfo.InvariantCulture),
        string s => Json(s),
        _ => Json(v.ToString()),
    };

    static string Json(string s)
    {
        var sb = new StringBuilder(s.Length + 2);
        sb.Append('"');
        foreach (char c in s)
        {
            switch (c)
            {
                case '\\': sb.Append("\\\\"); break;
                case '"': sb.Append("\\\""); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default:
                    if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("x4"));
                    else sb.Append(c);
                    break;
            }
        }
        sb.Append('"');
        return sb.ToString();
    }
}
