using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

/// <summary>
/// Measures Unity 6000.0.71f1 Editor behaviour for EditorGUIUtility.SetIconForObject and
/// EditorGUIUtility.GetIconForObject across GameObjects, MonoScripts, MonoBehaviours,
/// ScriptableObjects (user scripts and built-ins), MonoImporter.SetIcon persistence,
/// AssetPreview.GetMiniThumbnail / EditorGUIUtility.ObjectContent consumers, and non-iconable
/// Components/Assets.
/// </summary>
public static class ObjectIconsProbe
{
    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    public static void Record()
    {
        var outDir = Environment.GetEnvironmentVariable("OBJECT_ICONS_OUT");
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
            catch (Exception e)
            {
                res = "throws=" + e.GetType().Name;
            }
            finally { Application.logMessageReceived -= logCb; }
            string logs = capturedLogs.Count == 0 ? "<none>" : string.Join(";", capturedLogs);
            return res + "|logs=" + logs;
        }

        string DescribeTex(Texture t) => t == null ? "<null>" : t.GetType().Name + ":" + t.name;

        string ReadMetaIconLine(string assetPath)
        {
            var lines = File.ReadAllLines(assetPath + ".meta");
            for (int i = 0; i < lines.Length; i++)
            {
                string trimmed = lines[i].Trim();
                if (trimmed.StartsWith("icon:", StringComparison.Ordinal))
                    return trimmed;
            }
            return "<missing>";
        }

        const string depPath = "Assets/Scripts/DepBehaviour.cs";
        const string derivedPath = "Assets/Scripts/DerivedDepBehaviour.cs";
        const string dataScriptPath = "Assets/Scripts/DepData.cs";
        const string plainPath = "Assets/Scripts/PlainHelperClass.cs";
        const string prePath = "Assets/Scripts/PreIconedBehaviour.cs";

        var tex1 = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Tex.png");
        var tex2 = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Tex2.png");
        var matAsset = AssetDatabase.LoadAssetAtPath<Material>("Assets/Deps/Mat.mat");
        var textAsset = AssetDatabase.LoadAssetAtPath<TextAsset>("Assets/Deps/Text.txt");
        var dataAsset = AssetDatabase.LoadAssetAtPath<DepData>("Assets/Deps/Data.asset");
        var folderAsset = AssetDatabase.LoadAssetAtPath<Object>("Assets/Deps");
        var runtimeTex = new Texture2D(4, 4) { name = "RuntimeIconTex" };
        var runtimeTex2 = new Texture2D(4, 4) { name = "RuntimeIconTex2" };

        var depScript = AssetDatabase.LoadAssetAtPath<MonoScript>(depPath);
        var derivedScript = AssetDatabase.LoadAssetAtPath<MonoScript>(derivedPath);
        var dataScript = AssetDatabase.LoadAssetAtPath<MonoScript>(dataScriptPath);
        var plainScript = AssetDatabase.LoadAssetAtPath<MonoScript>(plainPath);
        var preScript = AssetDatabase.LoadAssetAtPath<MonoScript>(prePath);

        // ============================================================
        // 1. Pre-existing icon in .cs.meta (before any SetIconForObject)
        // ============================================================
        var goPre = new GameObject("PreIconHost");
        var preMb = goPre.AddComponent<PreIconedBehaviour>();
        Add("pre.initial", TryCall(() =>
        {
            var imp = (MonoImporter)AssetImporter.GetAtPath(prePath);
            var scriptIcon = EditorGUIUtility.GetIconForObject(preScript);
            var mbIcon = EditorGUIUtility.GetIconForObject(preMb);
            return "script=" + DescribeTex(scriptIcon)
                + "|sameTex1=" + ReferenceEquals(scriptIcon, tex1)
                + "|mbSame=" + ReferenceEquals(mbIcon, tex1)
                + "|imp=" + DescribeTex(imp.GetIcon())
                + "|thumbScript=" + DescribeTex(AssetPreview.GetMiniThumbnail(preScript))
                + "|thumbMb=" + DescribeTex(AssetPreview.GetMiniThumbnail(preMb))
                + "|objContentMb=" + DescribeTex(EditorGUIUtility.ObjectContent(preMb, typeof(PreIconedBehaviour)).image)
                + "|objContentNullType=" + DescribeTex(EditorGUIUtility.ObjectContent(null, typeof(PreIconedBehaviour)).image);
        }));
        Add("pre.overrideAndReimport", TryCall(() =>
        {
            EditorGUIUtility.SetIconForObject(preMb, tex2);
            var impBefore = (MonoImporter)AssetImporter.GetAtPath(prePath);
            string overridden = "script=" + DescribeTex(EditorGUIUtility.GetIconForObject(preScript))
                + "|mb=" + DescribeTex(EditorGUIUtility.GetIconForObject(preMb))
                + "|imp=" + DescribeTex(impBefore.GetIcon())
                + "|meta=" + ReadMetaIconLine(prePath);
            AssetDatabase.ImportAsset(prePath, ImportAssetOptions.ForceUpdate);
            var reloadedScript = AssetDatabase.LoadAssetAtPath<MonoScript>(prePath);
            string afterReimport = "script=" + DescribeTex(EditorGUIUtility.GetIconForObject(reloadedScript))
                + "|mb=" + DescribeTex(EditorGUIUtility.GetIconForObject(preMb))
                + "|sameTex1=" + ReferenceEquals(EditorGUIUtility.GetIconForObject(reloadedScript), tex1);
            EditorGUIUtility.SetIconForObject(reloadedScript, null);
            string cleared = "script=" + DescribeTex(EditorGUIUtility.GetIconForObject(reloadedScript))
                + "|mb=" + DescribeTex(EditorGUIUtility.GetIconForObject(preMb))
                + "|thumbMb=" + DescribeTex(AssetPreview.GetMiniThumbnail(preMb));
            return "overridden(" + overridden + ")|reimport(" + afterReimport + ")|cleared(" + cleared + ")";
        }));
        Object.DestroyImmediate(goPre);

        // ============================================================
        // 2. Null & destroyed object/icon error handling
        // ============================================================
        Add("err.getNull", TryCall(() => DescribeTex(EditorGUIUtility.GetIconForObject(null))));
        Add("err.setNullWithTex", TryCall(() => { EditorGUIUtility.SetIconForObject(null, tex1); return "ok"; }));
        Add("err.setNullWithNull", TryCall(() => { EditorGUIUtility.SetIconForObject(null, null); return "ok"; }));

        var deadGo = new GameObject("DeadGo");
        var deadMb = deadGo.AddComponent<DepBehaviour>();
        var deadSo = ScriptableObject.CreateInstance<DepData>();
        Object.DestroyImmediate(deadGo);
        Object.DestroyImmediate(deadSo);
        Add("err.getDeadGo", TryCall(() => DescribeTex(EditorGUIUtility.GetIconForObject(deadGo))));
        Add("err.setDeadGo", TryCall(() => { EditorGUIUtility.SetIconForObject(deadGo, tex1); return "ok"; }));
        Add("err.getDeadMb", TryCall(() => DescribeTex(EditorGUIUtility.GetIconForObject(deadMb))));
        Add("err.setDeadMb", TryCall(() => { EditorGUIUtility.SetIconForObject(deadMb, tex1); return "ok"; }));
        Add("err.getDeadSo", TryCall(() => DescribeTex(EditorGUIUtility.GetIconForObject(deadSo))));
        Add("err.setDeadSo", TryCall(() => { EditorGUIUtility.SetIconForObject(deadSo, tex1); return "ok"; }));

        Add("err.destroyedIconTex", TryCall(() =>
        {
            var tempGo = new GameObject("TempIconGo");
            var tempTex = new Texture2D(2, 2) { name = "TempDestroyTex" };
            EditorGUIUtility.SetIconForObject(tempGo, tempTex);
            bool beforeGo = ReferenceEquals(EditorGUIUtility.GetIconForObject(tempGo), tempTex);
            EditorGUIUtility.SetIconForObject(plainScript, tempTex);
            bool beforeScript = ReferenceEquals(EditorGUIUtility.GetIconForObject(plainScript), tempTex);
            Object.DestroyImmediate(tempTex);
            string afterDestroy = "go=" + DescribeTex(EditorGUIUtility.GetIconForObject(tempGo))
                + "|script=" + DescribeTex(EditorGUIUtility.GetIconForObject(plainScript));
            EditorGUIUtility.SetIconForObject(tempGo, tex1);
            EditorGUIUtility.SetIconForObject(tempGo, tempTex);
            string setDeadTex = DescribeTex(EditorGUIUtility.GetIconForObject(tempGo));
            Object.DestroyImmediate(tempGo);
            return "before=" + beforeGo + "," + beforeScript + "|afterDestroy(" + afterDestroy + ")|setDeadTex=" + setDeadTex;
        }));

        // ============================================================
        // 3. GameObject icons (instance-scoped, m_Icon, Instantiate, thumbnails)
        // ============================================================
        var go1 = new GameObject("IconGo1");
        var go2 = new GameObject("IconGo2");
        Add("go.setGetCloneAndSerialized", TryCall(() =>
        {
            EditorGUIUtility.SetIconForObject(go1, tex1);
            bool go2InitialNull = EditorGUIUtility.GetIconForObject(go2) == null;
            var soGo1 = new SerializedObject(go1);
            var prop1 = soGo1.FindProperty("m_Icon");
            bool propMatches = ReferenceEquals(prop1.objectReferenceValue, tex1);

            var clone = Object.Instantiate(go1);
            bool cloneHasIcon = ReferenceEquals(EditorGUIUtility.GetIconForObject(clone), tex1);
            EditorGUIUtility.SetIconForObject(clone, null);
            bool cloneClearedGo1Kept = EditorGUIUtility.GetIconForObject(clone) == null
                && ReferenceEquals(EditorGUIUtility.GetIconForObject(go1), tex1);
            Object.DestroyImmediate(clone);

            var soGo2 = new SerializedObject(go2);
            soGo2.FindProperty("m_Icon").objectReferenceValue = tex2;
            soGo2.ApplyModifiedPropertiesWithoutUndo();
            bool go2FromProp = ReferenceEquals(EditorGUIUtility.GetIconForObject(go2), tex2);

            string thumbs = "thumbGo1=" + DescribeTex(AssetPreview.GetMiniThumbnail(go1))
                + "|objContentGo1=" + DescribeTex(EditorGUIUtility.ObjectContent(go1, typeof(GameObject)).image);

            EditorGUIUtility.SetIconForObject(go1, runtimeTex);
            bool rtOk = ReferenceEquals(EditorGUIUtility.GetIconForObject(go1), runtimeTex)
                && ReferenceEquals(AssetPreview.GetMiniThumbnail(go1), runtimeTex);

            EditorGUIUtility.SetIconForObject(go1, null);
            soGo1.Update();
            bool clearedProp = soGo1.FindProperty("m_Icon").objectReferenceValue == null;
            string clearedThumb = DescribeTex(AssetPreview.GetMiniThumbnail(go1));

            return "go1=" + propMatches
                + "|go2InitialNull=" + go2InitialNull
                + "|clone=" + cloneHasIcon
                + "|cloneIndep=" + cloneClearedGo1Kept
                + "|go2FromProp=" + go2FromProp
                + "|" + thumbs
                + "|rt=" + rtOk
                + "|clearedProp=" + clearedProp
                + "|clearedThumb=" + clearedThumb;
        }));
        Object.DestroyImmediate(go1);
        Object.DestroyImmediate(go2);

        // ============================================================
        // 4. MonoBehaviour & MonoScript (shared per-MonoScript, derived independent)
        // ============================================================
        var goA = new GameObject("HostA");
        var goB = new GameObject("HostB");
        var goC = new GameObject("HostC");
        var mb1 = goA.AddComponent<DepBehaviour>();
        var mb2 = goB.AddComponent<DepBehaviour>();
        var derivedMb = goC.AddComponent<DerivedDepBehaviour>();

        Add("mb.setOnInstanceSharesWithScriptAndSiblings", TryCall(() =>
        {
            EditorGUIUtility.SetIconForObject(mb1, tex1);
            var imp = (MonoImporter)AssetImporter.GetAtPath(depPath);
            return "mb1=" + ReferenceEquals(EditorGUIUtility.GetIconForObject(mb1), tex1)
                + "|mb2=" + ReferenceEquals(EditorGUIUtility.GetIconForObject(mb2), tex1)
                + "|script=" + ReferenceEquals(EditorGUIUtility.GetIconForObject(depScript), tex1)
                + "|goA=" + DescribeTex(EditorGUIUtility.GetIconForObject(goA))
                + "|derivedMb=" + DescribeTex(EditorGUIUtility.GetIconForObject(derivedMb))
                + "|derivedScript=" + DescribeTex(EditorGUIUtility.GetIconForObject(derivedScript))
                + "|imp=" + DescribeTex(imp.GetIcon())
                + "|meta=" + ReadMetaIconLine(depPath);
        }));

        Add("mb.thumbnailsAndObjectContent", TryCall(() =>
        {
            return "thumbMb1=" + DescribeTex(AssetPreview.GetMiniThumbnail(mb1))
                + "|thumbMb2=" + DescribeTex(AssetPreview.GetMiniThumbnail(mb2))
                + "|thumbScript=" + DescribeTex(AssetPreview.GetMiniThumbnail(depScript))
                + "|thumbDerived=" + DescribeTex(AssetPreview.GetMiniThumbnail(derivedMb))
                + "|miniTypeMb=" + DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(DepBehaviour)))
                + "|miniTypeDerived=" + DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(DerivedDepBehaviour)))
                + "|contentMb1=" + DescribeTex(EditorGUIUtility.ObjectContent(mb1, typeof(DepBehaviour)).image)
                + "|contentScript=" + DescribeTex(EditorGUIUtility.ObjectContent(depScript, typeof(MonoScript)).image)
                + "|contentNullType=" + DescribeTex(EditorGUIUtility.ObjectContent(null, typeof(DepBehaviour)).image);
        }));

        Add("mb.saveAssetsDoesNotWriteMeta", TryCall(() =>
        {
            AssetDatabase.SaveAssets();
            return "metaAfterSave=" + ReadMetaIconLine(depPath)
                + "|stillSet=" + ReferenceEquals(EditorGUIUtility.GetIconForObject(depScript), tex1);
        }));

        Add("mb.setOnScriptAndRuntimeAndClear", TryCall(() =>
        {
            EditorGUIUtility.SetIconForObject(depScript, tex2);
            bool fromScript = ReferenceEquals(EditorGUIUtility.GetIconForObject(mb1), tex2)
                && ReferenceEquals(EditorGUIUtility.GetIconForObject(mb2), tex2)
                && ReferenceEquals(EditorGUIUtility.GetIconForObject(depScript), tex2);
            EditorGUIUtility.SetIconForObject(mb1, runtimeTex);
            bool fromRuntime = ReferenceEquals(EditorGUIUtility.GetIconForObject(mb2), runtimeTex)
                && ReferenceEquals(EditorGUIUtility.GetIconForObject(depScript), runtimeTex);
            EditorGUIUtility.SetIconForObject(mb2, null);
            bool cleared = EditorGUIUtility.GetIconForObject(mb1) == null
                && EditorGUIUtility.GetIconForObject(mb2) == null
                && EditorGUIUtility.GetIconForObject(depScript) == null;
            EditorGUIUtility.SetIconForObject(derivedMb, tex1);
            bool derivedOnly = ReferenceEquals(EditorGUIUtility.GetIconForObject(derivedMb), tex1)
                && ReferenceEquals(EditorGUIUtility.GetIconForObject(derivedScript), tex1)
                && EditorGUIUtility.GetIconForObject(mb1) == null;
            EditorGUIUtility.SetIconForObject(derivedScript, null);
            return "fromScript=" + fromScript + "|fromRuntime=" + fromRuntime
                + "|cleared=" + cleared + "|derivedOnly=" + derivedOnly;
        }));

        Add("script.plainNonBehaviourMonoScript", TryCall(() =>
        {
            EditorGUIUtility.SetIconForObject(plainScript, tex1);
            string setRes = "get=" + ReferenceEquals(EditorGUIUtility.GetIconForObject(plainScript), tex1)
                + "|thumb=" + DescribeTex(AssetPreview.GetMiniThumbnail(plainScript))
                + "|content=" + DescribeTex(EditorGUIUtility.ObjectContent(plainScript, typeof(MonoScript)).image);
            EditorGUIUtility.SetIconForObject(plainScript, null);
            return setRes + "|cleared=" + (EditorGUIUtility.GetIconForObject(plainScript) == null);
        }));

        // ============================================================
        // 5. ScriptableObject (user script vs built-in without user script)
        // ============================================================
        var so1 = ScriptableObject.CreateInstance<DepData>();
        var so2 = ScriptableObject.CreateInstance<DepData>();
        Add("so.userScriptSharedWithMonoScript", TryCall(() =>
        {
            string miniTypeBefore = DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(DepData)));
            EditorGUIUtility.SetIconForObject(so1, tex1);
            string shared = "miniTypeBefore=" + miniTypeBefore
                + "|so1=" + ReferenceEquals(EditorGUIUtility.GetIconForObject(so1), tex1)
                + "|so2=" + ReferenceEquals(EditorGUIUtility.GetIconForObject(so2), tex1)
                + "|asset=" + ReferenceEquals(EditorGUIUtility.GetIconForObject(dataAsset), tex1)
                + "|script=" + ReferenceEquals(EditorGUIUtility.GetIconForObject(dataScript), tex1)
                + "|thumbSo1=" + DescribeTex(AssetPreview.GetMiniThumbnail(so1))
                + "|thumbScript=" + DescribeTex(AssetPreview.GetMiniThumbnail(dataScript))
                + "|miniTypeSo=" + DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(DepData)))
                + "|contentSo1=" + DescribeTex(EditorGUIUtility.ObjectContent(so1, typeof(DepData)).image)
                + "|contentNullType=" + DescribeTex(EditorGUIUtility.ObjectContent(null, typeof(DepData)).image);
            EditorGUIUtility.SetIconForObject(dataScript, tex2);
            bool fromScript = ReferenceEquals(EditorGUIUtility.GetIconForObject(so1), tex2)
                && ReferenceEquals(EditorGUIUtility.GetIconForObject(so2), tex2);
            EditorGUIUtility.SetIconForObject(so2, null);
            bool cleared = EditorGUIUtility.GetIconForObject(so1) == null
                && EditorGUIUtility.GetIconForObject(dataScript) == null;
            return shared + "|fromScript=" + fromScript + "|cleared=" + cleared;
        }));

        var skin1 = ScriptableObject.CreateInstance<GUISkin>();
        var skin2 = ScriptableObject.CreateInstance<GUISkin>();
        var bareSo = ScriptableObject.CreateInstance<ScriptableObject>();
        var secSo = ScriptableObject.CreateInstance<SecondaryFileSo>();
        Add("so.builtinAndSecondaryScript", TryCall(() =>
        {
            EditorGUIUtility.SetIconForObject(skin1, tex1);
            EditorGUIUtility.SetIconForObject(bareSo, tex2);
            EditorGUIUtility.SetIconForObject(secSo, tex2);
            string res = "skin1Icon=" + DescribeTex(EditorGUIUtility.GetIconForObject(skin1))
                + "|skin2Icon=" + DescribeTex(EditorGUIUtility.GetIconForObject(skin2))
                + "|skinThumb=" + DescribeTex(AssetPreview.GetMiniThumbnail(skin1))
                + "|skinMiniType=" + DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(GUISkin)))
                + "|bareIcon=" + DescribeTex(EditorGUIUtility.GetIconForObject(bareSo))
                + "|secIcon=" + DescribeTex(EditorGUIUtility.GetIconForObject(secSo))
                + "|secScriptNull=" + (MonoScript.FromScriptableObject(secSo) == null);
            EditorGUIUtility.SetIconForObject(skin1, null);
            EditorGUIUtility.SetIconForObject(bareSo, null);
            EditorGUIUtility.SetIconForObject(secSo, null);
            return res;
        }));
        Object.DestroyImmediate(so1);
        Object.DestroyImmediate(so2);
        Object.DestroyImmediate(skin1);
        Object.DestroyImmediate(skin2);
        Object.DestroyImmediate(bareSo);
        Object.DestroyImmediate(secSo);

        // ============================================================
        // 5b. GetMiniTypeThumbnail for abstract, namespaced, and derived .cs scripts
        // ============================================================
        Add("miniType.scripts", TryCall(() =>
        {
            return "abstractMb=" + DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(AbstractDepBehaviour)))
                + "|abstractSo=" + DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(AbstractDepData)))
                + "|nsImage=" + DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(UnityEngine.UI.Image)))
                + "|nsSignal=" + DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(UnityEngine.Timeline.SignalAsset)))
                + "|derivedSignal=" + DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(DerivedSignalAsset)))
                + "|secondarySo=" + DescribeTex(AssetPreview.GetMiniTypeThumbnail(typeof(SecondaryFileSo)));
        }));

        // ============================================================
        // 6. MonoImporter.SetIcon + SaveAndReimport round-trip
        // ============================================================
        Add("importer.roundTrip", TryCall(() =>
        {
            var imp = (MonoImporter)AssetImporter.GetAtPath(depPath);
            imp.SetIcon(tex1);
            string beforeSave = DescribeTex(EditorGUIUtility.GetIconForObject(depScript))
                + "," + DescribeTex(EditorGUIUtility.GetIconForObject(mb1));
            imp.SaveAndReimport();
            var scriptAfter = AssetDatabase.LoadAssetAtPath<MonoScript>(depPath);
            string afterSave = DescribeTex(EditorGUIUtility.GetIconForObject(scriptAfter))
                + "," + DescribeTex(EditorGUIUtility.GetIconForObject(mb1))
                + ",thumb=" + DescribeTex(AssetPreview.GetMiniThumbnail(mb1));
            EditorGUIUtility.SetIconForObject(scriptAfter, tex2);
            string afterTransient = DescribeTex(EditorGUIUtility.GetIconForObject(scriptAfter))
                + ",imp=" + DescribeTex(((MonoImporter)AssetImporter.GetAtPath(depPath)).GetIcon());
            AssetDatabase.ImportAsset(depPath, ImportAssetOptions.ForceUpdate);
            var scriptReimported = AssetDatabase.LoadAssetAtPath<MonoScript>(depPath);
            string afterReimport = DescribeTex(EditorGUIUtility.GetIconForObject(scriptReimported))
                + "," + DescribeTex(EditorGUIUtility.GetIconForObject(mb1));
            var impClear = (MonoImporter)AssetImporter.GetAtPath(depPath);
            impClear.SetIcon(null);
            impClear.SaveAndReimport();
            var scriptCleared = AssetDatabase.LoadAssetAtPath<MonoScript>(depPath);
            string afterClear = DescribeTex(EditorGUIUtility.GetIconForObject(scriptCleared))
                + "," + DescribeTex(EditorGUIUtility.GetIconForObject(mb1));
            return "beforeSave=" + beforeSave
                + "|afterSave=" + afterSave
                + "|afterTransient=" + afterTransient
                + "|afterReimport=" + afterReimport
                + "|afterClear=" + afterClear;
        }));

        // ============================================================
        // 7. Non-script Components & Assets (must silently no-op & return null)
        // ============================================================
        var compGo = new GameObject("CompHost");
        var cam = compGo.AddComponent<Camera>();
        var mr = compGo.AddComponent<MeshRenderer>();
        var col = compGo.AddComponent<BoxCollider>();
        var clip = new AnimationClip { name = "TempClip" };
        var mesh = new Mesh { name = "TempMesh" };
        var runtimeMat = new Material(Shader.Find("Hidden/InternalErrorShader")) { name = "TempMat" };

        var nonIconables = new (string Label, Object Obj)[]
        {
            ("transform", compGo.transform),
            ("camera", cam),
            ("meshRenderer", mr),
            ("boxCollider", col),
            ("materialAsset", matAsset),
            ("materialRuntime", runtimeMat),
            ("textureAsset", tex2),
            ("textureRuntime", runtimeTex2),
            ("textAsset", textAsset),
            ("animationClip", clip),
            ("mesh", mesh),
            ("shader", runtimeMat.shader),
            ("folder", folderAsset),
        };
        foreach (var (label, obj) in nonIconables)
        {
            Add("nonIconable." + label, TryCall(() =>
            {
                EditorGUIUtility.SetIconForObject(obj, tex1);
                return DescribeTex(EditorGUIUtility.GetIconForObject(obj));
            }));
        }

        Object.DestroyImmediate(goA);
        Object.DestroyImmediate(goB);
        Object.DestroyImmediate(goC);
        Object.DestroyImmediate(compGo);
        Object.DestroyImmediate(clip);
        Object.DestroyImmediate(mesh);
        Object.DestroyImmediate(runtimeMat);
        Object.DestroyImmediate(runtimeTex);
        Object.DestroyImmediate(runtimeTex2);

        Directory.CreateDirectory(outDir);
        var sb = new StringBuilder();
        foreach (var (key, value) in rows)
        {
            sb.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":");
            AppendJson(sb, value);
            sb.Append("}\n");
        }
        sb.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(outDir, "values.jsonl"), sb.ToString());
    }

    static string Escape(string s)
    {
        if (s == null) return "";
        var sb = new StringBuilder(s.Length);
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
        return sb.ToString();
    }

    static void AppendJson(StringBuilder sb, object v)
    {
        if (v == null) sb.Append("null");
        else if (v is bool b) sb.Append(b ? "true" : "false");
        else if (v is int i) sb.Append(i);
        else sb.Append('"').Append(Escape(v.ToString())).Append('"');
    }
}
