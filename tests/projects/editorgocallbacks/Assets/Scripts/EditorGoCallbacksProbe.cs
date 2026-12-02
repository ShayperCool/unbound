using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEngine;
#if UNITY_EDITOR
using UnityEditor;
using UnityEditor.Callbacks;
#endif

public class EditorGoCallbacksProbe : MonoBehaviour
{
    static bool s_Ran;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (s_Ran) return;
        s_Ran = true;
        Run();
    }

    static readonly List<string> s_Rows = new List<string>();

    static void Row(string key, object value)
    {
        string text = value == null ? "<null>" : Convert.ToString(value, CultureInfo.InvariantCulture);
        s_Rows.Add("{\"k\":\"" + Esc(key) + "\",\"v\":\"" + Esc(text) + "\"}");
    }

    static string Esc(string s)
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
                    if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
                    else sb.Append(c);
                    break;
            }
        }
        return sb.ToString();
    }

    static string Try(Func<string> f)
    {
        try { return f(); }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return "EX:" + tie.InnerException.GetType().Name + ":" + tie.InnerException.Message;
        }
        catch (Exception e) { return "EX:" + e.GetType().Name + ":" + e.Message; }
    }

    static string TryType(Func<string> f)
    {
        try { return f(); }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return "EX:" + tie.InnerException.GetType().Name;
        }
        catch (Exception e) { return "EX:" + e.GetType().Name; }
    }

    static string V2(Vector2 v) => $"{v.x.ToString("0.###", CultureInfo.InvariantCulture)},{v.y.ToString("0.###", CultureInfo.InvariantCulture)}";
    static string V3(Vector3 v) => $"{v.x.ToString("0.###", CultureInfo.InvariantCulture)},{v.y.ToString("0.###", CultureInfo.InvariantCulture)},{v.z.ToString("0.###", CultureInfo.InvariantCulture)}";

    public class ProbeRefHolder : MonoBehaviour
    {
        public int number;
        public GameObject linked;
        public ProbeRefHolder peer;
    }

    public class ProbePreviewTarget : ScriptableObject
    {
        public int seed;
    }

#if UNITY_EDITOR
    #pragma warning disable 618
    public class ProbePostProcessAttr : PostProcessAttribute
    {
        public ProbePostProcessAttr(int order) { m_CallbackOrder = order; m_PostprocessOrder = order + 10; }
    }
    #pragma warning restore 618

    [CustomEditor(typeof(ProbePreviewTarget))]
    public class ProbePreviewTargetEditor : Editor
    {
        public override Texture2D RenderStaticPreview(string assetPath, UnityEngine.Object[] subAssets, int width, int height)
        {
            var tex = new Texture2D(width, height, TextureFormat.RGBA32, false);
            tex.name = $"CustomPreview:{assetPath}:{width}x{height}:{subAssets?.Length ?? -1}";
            return tex;
        }
    }

    static readonly List<string> s_Logs = new List<string>();
    static void CaptureLog(string condition, string stackTrace, LogType type)
    {
        s_Logs.Add($"{type}:{condition}");
    }

    static string CaptureLogs(Action action)
    {
        s_Logs.Clear();
        Application.logMessageReceived += CaptureLog;
        try { action(); }
        finally { Application.logMessageReceived -= CaptureLog; }
        return s_Logs.Count == 0 ? "<none>" : string.Join(" | ", s_Logs);
    }

    static void Run()
    {
        string outDir = Environment.GetEnvironmentVariable("EDITOR_GO_CALLBACKS_OUT");
        if (string.IsNullOrEmpty(outDir)) return;

        try
        {
            RecordGameObjectUtility();
            RecordCallbacks();
            RecordEditorGuiUtility();
            RecordEditorApplicationTitle();
            RecordAssetPreview();
            RecordBuildPipeline();
            RecordEditorUtilityParseMenuName();

            s_Rows.Add("{\"k\":\"complete\",\"v\":true}");
        }
        catch (Exception e)
        {
            Row("run.exception", e.GetType().FullName + ":" + e.Message);
        }
        finally
        {
            Directory.CreateDirectory(outDir);
            File.WriteAllText(Path.Combine(outDir, "values.jsonl"), string.Join("\n", s_Rows) + "\n");
            if (Application.isBatchMode) EditorApplication.Exit(0);
        }
    }

    static void RecordGameObjectUtility()
    {
        // Internal GetFirstItemPathAfterGameObjectCreationMenuItems
        var firstItemMethod = typeof(GameObjectUtility).GetMethod(
            "GetFirstItemPathAfterGameObjectCreationMenuItems",
            BindingFlags.Static | BindingFlags.NonPublic);
        Row("go.firstItemAfterCreate", Try(() => firstItemMethod?.Invoke(null, null)?.ToString() ?? "<null>"));

        // DuplicateGameObject / DuplicateGameObjects validation
        Row("go.dup.null", TryType(() => { GameObjectUtility.DuplicateGameObject(null); return "ok"; }));
        Row("go.dups.null", TryType(() => { GameObjectUtility.DuplicateGameObjects(null); return "ok"; }));
        Row("go.dups.empty", GameObjectUtility.DuplicateGameObjects(Array.Empty<GameObject>()).Length.ToString(CultureInfo.InvariantCulture));
        Row("go.dups.hasNull", TryType(() => { GameObjectUtility.DuplicateGameObjects(new GameObject[] { null }); return "ok"; }));

        // Persistent asset throws ArgumentException
        var prefabAsset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/MissingScriptPrefab.prefab");
        Row("go.missingPrefab.loaded", (prefabAsset != null).ToString());
        if (prefabAsset != null)
        {
            Row("go.dup.persistent", TryType(() => { GameObjectUtility.DuplicateGameObject(prefabAsset); return "ok"; }));
            Row("go.dups.persistent", TryType(() => { GameObjectUtility.DuplicateGameObjects(new[] { prefabAsset }); return "ok"; }));
        }

        // DuplicateGameObject on root + child + components + flags + activeSelf
        var root = new GameObject("DupTarget");
        var child = new GameObject("DupChild");
        child.transform.SetParent(root.transform, false);
        root.transform.position = new Vector3(1f, 2f, 3f);
        child.transform.localPosition = new Vector3(4f, 5f, 6f);
        root.layer = 5;
        root.SetActive(false);
        GameObjectUtility.SetStaticEditorFlags(root, StaticEditorFlags.ContributeGI | StaticEditorFlags.BatchingStatic);
        var holder = root.AddComponent<ProbeRefHolder>();
        holder.number = 42;
        holder.linked = child;
        holder.peer = holder;

        var prevSel = Selection.objects;
        Selection.activeGameObject = null;
        Undo.IncrementCurrentGroup();
        var dup1 = GameObjectUtility.DuplicateGameObject(root);
        Undo.FlushUndoRecordObjects();
        string undoName1 = Undo.GetCurrentGroupName();
        var dup1Holder = dup1 != null ? dup1.GetComponent<ProbeRefHolder>() : null;
        var dup1Child = dup1 != null && dup1.transform.childCount > 0 ? dup1.transform.GetChild(0).gameObject : null;
        Row("go.dup.single.basic", dup1 == null ? "<null>" :
            $"{dup1.name}|{dup1.transform.parent == null}|{dup1.activeSelf}|{dup1.layer}|{(int)GameObjectUtility.GetStaticEditorFlags(dup1)}|{V3(dup1.transform.position)}|{dup1.transform.childCount}");
        Row("go.dup.single.child", dup1Child == null ? "<null>" :
            $"{dup1Child.name}|{V3(dup1Child.transform.localPosition)}|{dup1Child != child}");
        Row("go.dup.single.refs", dup1Holder == null ? "<null>" :
            $"{dup1Holder.number}|{dup1Holder.linked == dup1Child}|{dup1Holder.peer == dup1Holder}");
        Row("go.dup.single.selectionChanged", (Selection.activeGameObject == dup1).ToString() + "|" + (Selection.activeGameObject == null).ToString());
        Row("go.dup.single.undo", undoName1);
        Row("go.dup.single.siblingDelta", dup1 == null ? "<null>" : (dup1.transform.GetSiblingIndex() - root.transform.GetSiblingIndex()).ToString(CultureInfo.InvariantCulture));

        // Second duplicate naming
        var dup2 = GameObjectUtility.DuplicateGameObject(root);
        Row("go.dup.second.name", dup2 != null ? dup2.name : "<null>");

        // Duplicate child under parent with 2 siblings to check sibling insertion index
        var parentGo = new GameObject("DupParent");
        var sub = new GameObject("SubItem");
        var sub2 = new GameObject("SubItemTail");
        sub.transform.SetParent(parentGo.transform, false);
        sub2.transform.SetParent(parentGo.transform, false);
        sub.transform.localPosition = new Vector3(7f, 8f, 9f);
        var subDup = GameObjectUtility.DuplicateGameObject(sub);
        Row("go.dup.child", subDup == null ? "<null>" :
            $"{subDup.name}|{subDup.transform.parent == parentGo.transform}|{V3(subDup.transform.localPosition)}|{subDup.transform.GetSiblingIndex()}|{parentGo.transform.childCount}");

        // DuplicateGameObjects with two linked peers
        var peerA = new GameObject("PeerA");
        var peerB = new GameObject("PeerB");
        var hA = peerA.AddComponent<ProbeRefHolder>();
        var hB = peerB.AddComponent<ProbeRefHolder>();
        hA.peer = hB;
        hB.peer = hA;
        Undo.IncrementCurrentGroup();
        var peerDups = GameObjectUtility.DuplicateGameObjects(new[] { peerA, peerB });
        Undo.FlushUndoRecordObjects();
        Row("go.dups.peers.undo", Undo.GetCurrentGroupName());
        Row("go.dups.peers.len", peerDups.Length.ToString(CultureInfo.InvariantCulture));
        if (peerDups.Length == 2)
        {
            var dhA = peerDups[0].GetComponent<ProbeRefHolder>();
            var dhB = peerDups[1].GetComponent<ProbeRefHolder>();
            Row("go.dups.peers.names", $"{peerDups[0].name}|{peerDups[1].name}");
            Row("go.dups.peers.crossRemap", $"{dhA.peer == dhB}|{dhB.peer == dhA}|{dhA.peer == hB}");
        }

        // DuplicateGameObjects with parent and child both in input
        var pcParent = new GameObject("PCParent");
        var pcChild = new GameObject("PCChild");
        pcChild.transform.SetParent(pcParent.transform, false);
        var pcDups = GameObjectUtility.DuplicateGameObjects(new[] { pcParent, pcChild });
        Row("go.dups.parentChild", $"{pcDups.Length}|{string.Join(",", pcDups.Select(x => x != null ? x.name : "<null>"))}");

        // DuplicateGameObjects with duplicate element [x, x]
        var sameGo = new GameObject("SameElem");
        var sameDups = GameObjectUtility.DuplicateGameObjects(new[] { sameGo, sameGo });
        Row("go.dups.sameElem", $"{sameDups.Length}|{string.Join(",", sameDups.Select(x => x != null ? x.name : "<null>"))}");

        // DuplicateGameObjects with two siblings under a parent (checks sibling insertion order)
        var sibParent = new GameObject("SibParent");
        var sib0 = new GameObject("Sib0");
        var sib1 = new GameObject("Sib1");
        var sib2 = new GameObject("Sib2");
        var sib3 = new GameObject("Sib3");
        foreach (var s in new[] { sib0, sib1, sib2, sib3 })
            s.transform.SetParent(sibParent.transform, false);
        var sibDups = GameObjectUtility.DuplicateGameObjects(new[] { sib1, sib2 });
        var sibNames = Enumerable.Range(0, sibParent.transform.childCount).Select(i => sibParent.transform.GetChild(i).name);
        Row("go.dups.twoSiblings", $"{sibDups.Length}|{string.Join(",", sibNames)}");
        UnityEngine.Object.DestroyImmediate(sibParent);

        // Missing script helpers
        Row("go.missing.countNull", TryType(() => GameObjectUtility.GetMonoBehavioursWithMissingScriptCount(null).ToString(CultureInfo.InvariantCulture)));
        Row("go.missing.removeNull", TryType(() => GameObjectUtility.RemoveMonoBehavioursWithMissingScript(null).ToString(CultureInfo.InvariantCulture)));
        Row("go.missing.countClean", GameObjectUtility.GetMonoBehavioursWithMissingScriptCount(root).ToString(CultureInfo.InvariantCulture));
        Row("go.missing.removeClean", GameObjectUtility.RemoveMonoBehavioursWithMissingScript(root).ToString(CultureInfo.InvariantCulture));

        if (prefabAsset != null)
        {
            Row("go.missing.prefabAsset", GameObjectUtility.GetMonoBehavioursWithMissingScriptCount(prefabAsset).ToString(CultureInfo.InvariantCulture));
            var inst = (GameObject)UnityEngine.Object.Instantiate(prefabAsset);
            int before = GameObjectUtility.GetMonoBehavioursWithMissingScriptCount(inst);
            int removed = GameObjectUtility.RemoveMonoBehavioursWithMissingScript(inst);
            int after = GameObjectUtility.GetMonoBehavioursWithMissingScriptCount(inst);
            int removedAgain = GameObjectUtility.RemoveMonoBehavioursWithMissingScript(inst);
            Row("go.missing.inst", $"{before}|{removed}|{after}|{removedAgain}");
            UnityEngine.Object.DestroyImmediate(inst);
        }

        Selection.objects = prevSel;
        foreach (var o in new[] { root, dup1, dup2, parentGo, peerA, peerB, pcParent, sameGo }
            .Concat(peerDups).Concat(pcDups).Concat(sameDups))
            if (o != null) UnityEngine.Object.DestroyImmediate(o);
    }

    static void RecordCallbacks()
    {
        var raType = new RunAfterClassAttribute(typeof(string));
        var raAqn = new RunAfterClassAttribute(typeof(int).AssemblyQualifiedName);
        var raBad = new RunAfterClassAttribute("No.Such.Type, NoSuchAsm");
        var raEmpty = new RunAfterClassAttribute("");
        Row("cb.runAfterClass", $"{raType.classType == typeof(string)}|{raAqn.classType == typeof(int)}|{raBad.classType == null}|{raEmpty.classType == null}");
        Row("cb.runAfterClass.null", TryType(() => { _ = new RunAfterClassAttribute((string)null); return "ok"; }));

        var rbType = new RunBeforeClassAttribute(typeof(string));
        var rbAqn = new RunBeforeClassAttribute(typeof(int).AssemblyQualifiedName);
        var rbBad = new RunBeforeClassAttribute("No.Such.Type, NoSuchAsm");
        var rbEmpty = new RunBeforeClassAttribute("");
        Row("cb.runBeforeClass", $"{rbType.classType == typeof(string)}|{rbAqn.classType == typeof(int)}|{rbBad.classType == null}|{rbEmpty.classType == null}");
        Row("cb.runBeforeClass.null", TryType(() => { _ = new RunBeforeClassAttribute((string)null); return "ok"; }));

        var raAsm = new RunAfterAssemblyAttribute("MyAsm");
        var rbAsm = new RunBeforeAssemblyAttribute("OtherAsm");
        var raPkg = new RunAfterPackageAttribute("com.unity.test");
        var rbPkg = new RunBeforePackageAttribute("com.unity.other");
        Row("cb.names", $"{raAsm.assemblyName}|{rbAsm.assemblyName}|{raPkg.packageName}|{rbPkg.packageName}");

        var regType = typeof(RunAfterClassAttribute).Assembly.GetType("UnityEditor.Callbacks.RegisterPluginsAttribute");
        if (regType != null)
        {
            var r0 = (CallbackOrderAttribute)Activator.CreateInstance(regType);
            var r7 = (CallbackOrderAttribute)Activator.CreateInstance(regType, 7);
            var orderProp = typeof(CallbackOrderAttribute).GetProperty("callbackOrder", BindingFlags.Instance | BindingFlags.NonPublic);
            Row("cb.registerPlugins", $"{orderProp?.GetValue(r0)}|{orderProp?.GetValue(r7)}");
        }

        var pp = new ProbePostProcessAttr(5);
        var ppOrderProp = typeof(CallbackOrderAttribute).GetProperty("callbackOrder", BindingFlags.Instance | BindingFlags.NonPublic);
        #pragma warning disable 618
        var ppOldProp = typeof(PostProcessAttribute).GetProperty("GetPostprocessOrder", BindingFlags.Instance | BindingFlags.NonPublic);
        #pragma warning restore 618
        Row("cb.postProcess", $"{ppOrderProp?.GetValue(pp)}|{ppOldProp?.GetValue(pp)}");
    }

    static void RecordEditorGuiUtility()
    {
        var orig = EditorGUIUtility.GetIconSize();
        EditorGUIUtility.SetIconSize(new Vector2(12f, 14f));
        string inside1, inside2, after2, after1, afterDouble;
        using (var s1 = new EditorGUIUtility.IconSizeScope(new Vector2(32f, 32f)))
        {
            inside1 = V2(EditorGUIUtility.GetIconSize());
            using (var s2 = new EditorGUIUtility.IconSizeScope(new Vector2(64f, 48f)))
            {
                inside2 = V2(EditorGUIUtility.GetIconSize());
            }
            after2 = V2(EditorGUIUtility.GetIconSize());
            s1.Dispose();
            after1 = V2(EditorGUIUtility.GetIconSize());
        }
        afterDouble = V2(EditorGUIUtility.GetIconSize());
        EditorGUIUtility.SetIconSize(orig);
        Row("gui.iconScope", $"{inside1}|{inside2}|{after2}|{after1}|{afterDouble}");

        // PropertyCallbackScope
        int calls = 0;
        Action<Rect, SerializedProperty> cb = (r, p) => calls++;
        var beginEvent = typeof(EditorGUIUtility).GetField("beginProperty", BindingFlags.Static | BindingFlags.NonPublic);
        int count0 = ((Delegate)beginEvent?.GetValue(null))?.GetInvocationList().Length ?? 0;
        int countIn, countOut, countDouble;
        using (var ps = new EditorGUIUtility.PropertyCallbackScope(cb))
        {
            countIn = ((Delegate)beginEvent?.GetValue(null))?.GetInvocationList().Length ?? 0;
            ps.Dispose();
            countOut = ((Delegate)beginEvent?.GetValue(null))?.GetInvocationList().Length ?? 0;
        }
        countDouble = ((Delegate)beginEvent?.GetValue(null))?.GetInvocationList().Length ?? 0;
        using (var psNull = new EditorGUIUtility.PropertyCallbackScope(null)) { }
        Row("gui.propScope", $"{countIn - count0}|{countOut - count0}|{countDouble - count0}|{calls}");

        // LoadGeneratedIconOrNormalIcon
        var loadGen = typeof(EditorGUIUtility).GetMethod("LoadGeneratedIconOrNormalIcon", BindingFlags.Static | BindingFlags.NonPublic);
        if (loadGen != null)
        {
            var t1 = loadGen.Invoke(null, new object[] { "MoveTool" }) as Texture2D;
            var t2 = loadGen.Invoke(null, new object[] { "d_MoveTool" }) as Texture2D;
            var t3 = loadGen.Invoke(null, new object[] { "NoSuchIcon_XYZ_12345" }) as Texture2D;
            Row("gui.loadGenIcon", $"{(t1 != null ? t1.name : "<null>")}|{(t2 != null ? t2.name : "<null>")}|{(t3 != null ? t3.name : "<null>")}");
        }

        // RegisterResourceForCleanupOnDomainReload
        var regCleanup = typeof(EditorGUIUtility).GetMethod("RegisterResourceForCleanupOnDomainReload", BindingFlags.Static | BindingFlags.NonPublic);
        if (regCleanup != null)
        {
            var tmpTex = new Texture2D(2, 2);
            Row("gui.regCleanup", Try(() => { regCleanup.Invoke(null, new object[] { tmpTex }); return "ok"; }));
            UnityEngine.Object.DestroyImmediate(tmpTex);
        }
    }

    static void RecordEditorApplicationTitle()
    {
        #pragma warning disable 618
        var d5 = new ApplicationTitleDescriptor("MyProj", "6000.0.71f1", "MyScene", "Android", false);
        #pragma warning restore 618
        Row("app.desc5", $"{d5.title}|{d5.projectName}|{d5.unityProductName}|{d5.unityVersion}|{d5.activeSceneName}|{d5.targetName}|{d5.codeCoverageEnabled}");

        var ctor6 = typeof(ApplicationTitleDescriptor).GetConstructor(
            BindingFlags.Instance | BindingFlags.NonPublic,
            null,
            new[] { typeof(string), typeof(string), typeof(string), typeof(string), typeof(string), typeof(bool) },
            null);
        var d6 = (ApplicationTitleDescriptor)ctor6.Invoke(new object[] { "ProjA", "UnityPro", "6000.0.71f1", "SceneB", "", true });
        Row("app.desc6", $"{d6.title}|{d6.projectName}|{d6.unityProductName}|{d6.unityVersion}|{d6.activeSceneName}|{d6.targetName}|{d6.codeCoverageEnabled}");

        var getDefaultTitle = typeof(EditorApplication).GetMethod("GetDefaultMainWindowTitle", BindingFlags.Static | BindingFlags.NonPublic);
        string t5 = (string)getDefaultTitle.Invoke(null, new object[] { d5 });
        string t6 = (string)getDefaultTitle.Invoke(null, new object[] { d6 });
        string p5 = Application.platform == RuntimePlatform.OSXEditor ? "MyScene - MyProj" : "MyProj - MyScene";
        string p6 = Application.platform == RuntimePlatform.OSXEditor ? "SceneB - ProjA" : "ProjA - SceneB";
        Row("app.defaultTitle.5", $"{t5.StartsWith(p5, StringComparison.Ordinal)}|{(t5.StartsWith(p5, StringComparison.Ordinal) ? t5.Substring(p5.Length) : t5)}");
        Row("app.defaultTitle.6", $"{t6.StartsWith(p6, StringComparison.Ordinal)}|{(t6.StartsWith(p6, StringComparison.Ordinal) ? t6.Substring(p6.Length) : t6)}");

        var getDesc = typeof(EditorApplication).GetMethod("GetApplicationTitleDescriptor", BindingFlags.Static | BindingFlags.NonPublic);
        if (getDesc != null)
        {
            var cur = (ApplicationTitleDescriptor)getDesc.Invoke(null, null);
            Row("app.curDesc", $"{cur.unityProductName}|{cur.unityVersion}|{cur.codeCoverageEnabled}|{!string.IsNullOrEmpty(cur.projectName)}|{!string.IsNullOrEmpty(cur.activeSceneName)}|{!string.IsNullOrEmpty(cur.title)}");
        }

        var buildTitle = typeof(EditorApplication).GetMethod("BuildMainWindowTitle", BindingFlags.Static | BindingFlags.NonPublic);
        Action<ApplicationTitleDescriptor> handler = desc => { desc.title = "CUSTOM:" + desc.unityProductName + ":" + desc.unityVersion; };
        EditorApplication.updateMainWindowTitle += handler;
        try
        {
            Row("app.buildTitle.hook", (string)buildTitle.Invoke(null, null));
        }
        finally
        {
            EditorApplication.updateMainWindowTitle -= handler;
        }
    }

    static void RecordAssetPreview()
    {
        var go = new GameObject("PreviewGO");
        var tex = new Texture2D(4, 4);
        var mat = new Material(Shader.Find("Hidden/InternalErrorShader") ?? Shader.Find("Sprites/Default"));

        // GetMiniTypeThumbnail(Object)
        var miniObj = typeof(AssetPreview).GetMethod("GetMiniTypeThumbnail", BindingFlags.Static | BindingFlags.NonPublic, null, new[] { typeof(UnityEngine.Object) }, null);
        Row("ap.miniObj.null", (miniObj.Invoke(null, new object[] { null }) as Texture2D)?.name ?? "<null>");
        Row("ap.miniObj.go", (miniObj.Invoke(null, new object[] { go }) as Texture2D)?.name ?? "<null>");
        Row("ap.miniObj.tex", (miniObj.Invoke(null, new object[] { tex }) as Texture2D)?.name ?? "<null>");
        Row("ap.miniObj.mat", (miniObj.Invoke(null, new object[] { mat }) as Texture2D)?.name ?? "<null>");

        // GetMiniTypeThumbnailFromClassID(int)
        var miniCid = typeof(AssetPreview).GetMethod("GetMiniTypeThumbnailFromClassID", BindingFlags.Static | BindingFlags.NonPublic);
        foreach (int cid in new[] { 1, 4, 21, 28, 114, -1, 999999 })
            Row("ap.miniCid." + cid, (miniCid.Invoke(null, new object[] { cid }) as Texture2D)?.name ?? "<null>");

        // Cache / loading state queries
        Row("ap.loading.single0", AssetPreview.IsLoadingAssetPreview(0).ToString());
        Row("ap.loading.singleGo", AssetPreview.IsLoadingAssetPreview(go.GetInstanceID()).ToString());
        Row("ap.loading.any", AssetPreview.IsLoadingAssetPreviews().ToString());
        var hasNew = typeof(AssetPreview).GetMethod("HasAnyNewPreviewTexturesAvailable", BindingFlags.Static | BindingFlags.NonPublic, null, Type.EmptyTypes, null);
        Row("ap.hasNew", hasNew?.Invoke(null, null)?.ToString() ?? "<missing>");
        var hasPreview = typeof(AssetPreview).GetMethod("HasAssetPreview", BindingFlags.Static | BindingFlags.NonPublic);
        Row("ap.hasPreview.go", hasPreview?.Invoke(null, new object[] { go.GetInstanceID(), 0 })?.ToString() ?? "<missing>");
        Row("ap.getPreview.null", (AssetPreview.GetAssetPreview(null) == null).ToString());
        Row("ap.getPreview.sceneGo", (AssetPreview.GetAssetPreview(go) == null).ToString());
        var getPrevGuid = typeof(AssetPreview).GetMethod("GetAssetPreviewFromGUID", BindingFlags.Static | BindingFlags.NonPublic, null, new[] { typeof(string) }, null);
        Row("ap.getPreviewGuid.empty", (getPrevGuid?.Invoke(null, new object[] { "" }) == null).ToString());
        Row("ap.getPreviewGuid.bad", (getPrevGuid?.Invoke(null, new object[] { "00000000000000000000000000000000" }) == null).ToString());
        Row("ap.setCacheSize", Try(() => { AssetPreview.SetPreviewTextureCacheSize(64); return "ok"; }));
        var clearTemp = typeof(AssetPreview).GetMethod("ClearTemporaryAssetPreviews", BindingFlags.Static | BindingFlags.NonPublic);
        var delMgr = typeof(AssetPreview).GetMethod("DeletePreviewTextureManagerByID", BindingFlags.Static | BindingFlags.NonPublic);
        Row("ap.clearTemp", Try(() => { clearTemp?.Invoke(null, null); return "ok"; }));
        Row("ap.delMgr", Try(() => { delMgr?.Invoke(null, new object[] { 12345 }); return "ok"; }));

        // AssetPreviewUpdater.CreatePreview
        var updaterType = typeof(AssetPreview).Assembly.GetType("UnityEditor.AssetPreviewUpdater");
        if (updaterType != null)
        {
            var createPrev = updaterType.GetMethod("CreatePreview", BindingFlags.Static | BindingFlags.Public);
            var customTarget = ScriptableObject.CreateInstance<ProbePreviewTarget>();
            var customTex = createPrev?.Invoke(null, new object[] { customTarget, new UnityEngine.Object[0], "Assets/Fake.asset", 32, 24 }) as Texture2D;
            Row("ap.updater.custom", customTex == null ? "<null>" : $"{customTex.name}|{customTex.width}x{customTex.height}");
            var plainTex = createPrev?.Invoke(null, new object[] { go, new UnityEngine.Object[0], "Assets/FakeGo.prefab", 32, 24 }) as Texture2D;
            Row("ap.updater.plain", (plainTex == null).ToString());
            if (customTex != null) UnityEngine.Object.DestroyImmediate(customTex);
            if (plainTex != null) UnityEngine.Object.DestroyImmediate(plainTex);
            UnityEngine.Object.DestroyImmediate(customTarget);
        }

        UnityEngine.Object.DestroyImmediate(mat);
        UnityEngine.Object.DestroyImmediate(tex);
        UnityEngine.Object.DestroyImmediate(go);
    }

    static void RecordBuildPipeline()
    {
        // ValidateScenePaths
        var valScenes = typeof(BuildPipeline).GetMethod("ValidateScenePaths", BindingFlags.Static | BindingFlags.NonPublic);
        if (valScenes != null)
        {
            string CallVal(string[] scenes)
            {
                object[] args = { scenes, null };
                bool ok = (bool)valScenes.Invoke(null, args);
                return $"{ok}|{args[1]}";
            }
            Row("bp.valScenes.null", CallVal(null));
            Row("bp.valScenes.empty", CallVal(Array.Empty<string>()));
            Row("bp.valScenes.ok", CallVal(new[] { "Assets/Scenes/Main.unity", "Assets\\Scenes\\Sub.unity" }));
            Row("bp.valScenes.tripleSlash", CallVal(new[] { "Assets///Bad.unity" }));
            Row("bp.valScenes.tripleBackslash", CallVal(new[] { "Assets\\\\\\Bad.unity" }));
        }

        // ValidateLocationPathNameForBuildTarget
        var valLoc = typeof(BuildPipeline).GetMethod("ValidateLocationPathNameForBuildTarget", BindingFlags.Static | BindingFlags.NonPublic);
        if (valLoc != null)
        {
            string CallLoc(string loc, BuildTarget t, int sub, BuildOptions opt)
            {
                object[] args = { loc, t, sub, opt, null };
                bool ok = (bool)valLoc.Invoke(null, args);
                return $"{ok}|{args[4]}";
            }
            Row("bp.valLoc.empty", CallLoc("", BuildTarget.Android, 0, BuildOptions.None));
            Row("bp.valLoc.dirSlashAndroid", CallLoc("Builds/And/", BuildTarget.Android, 0, BuildOptions.None));
            Row("bp.valLoc.dirSlashWebGL", CallLoc("Builds/Web/", BuildTarget.WebGL, 0, BuildOptions.None));
            Row("bp.valLoc.fileAndroid", CallLoc("Builds/And/Game.apk", BuildTarget.Android, 0, BuildOptions.None));
        }

        // GetPlayerConnectionInitiateMode across installed/host/cross-platform targets & options
        var hostTarget = Application.platform == RuntimePlatform.OSXEditor
            ? BuildTarget.StandaloneOSX
            : BuildTarget.StandaloneLinux64;
        bool iosInstalled = BuildPipeline.IsBuildTargetSupported(BuildTargetGroup.iOS, BuildTarget.iOS);
        foreach (var (label, t) in new[] {
            ("host", hostTarget),
            ("Android", BuildTarget.Android),
            ("iOS", BuildTarget.iOS),
            ("WebGL", BuildTarget.WebGL),
            ("StandaloneWindows64", BuildTarget.StandaloneWindows64),
            ("NoTarget", BuildTarget.NoTarget),
        })
        {
            var mNone = BuildPipeline.GetPlayerConnectionInitiateMode(t, BuildOptions.None);
            var mHost = BuildPipeline.GetPlayerConnectionInitiateMode(t, BuildOptions.ConnectToHost);
            var mProf = BuildPipeline.GetPlayerConnectionInitiateMode(t, BuildOptions.ConnectWithProfiler);
            if (label == "host")
            {
                var expectedProf = hostTarget == BuildTarget.StandaloneOSX
                    ? PlayerConnectionInitiateMode.PlayerConnectsToHost
                    : PlayerConnectionInitiateMode.PlayerListens;
                Row("bp.connMode.host", mNone == PlayerConnectionInitiateMode.PlayerListens
                    && mHost == PlayerConnectionInitiateMode.PlayerConnectsToHost
                    && mProf == expectedProf ? "match" : $"{mNone}|{mHost}|{mProf}");
            }
            else if (label == "iOS")
            {
                var expectedProf = iosInstalled
                    ? PlayerConnectionInitiateMode.PlayerConnectsToHost
                    : PlayerConnectionInitiateMode.PlayerListens;
                Row("bp.connMode.iOS", mNone == PlayerConnectionInitiateMode.PlayerListens
                    && mHost == PlayerConnectionInitiateMode.PlayerConnectsToHost
                    && mProf == expectedProf ? "match" : $"{mNone}|{mHost}|{mProf}");
            }
            else
            {
                Row("bp.connMode." + label, $"{mNone}|{mHost}|{mProf}");
            }
        }

        // BuildTargetDiscovery.GetPlatformProfileSuffix across targets
        var btdType = typeof(BuildPipeline).Assembly.GetType("UnityEditor.BuildTargetDiscovery");
        var getSuffix = btdType?.GetMethod("GetPlatformProfileSuffix", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
        if (getSuffix != null)
        {
            foreach (var (label, t) in new[] {
                ("host", hostTarget),
                ("Android", BuildTarget.Android),
                ("iOS", BuildTarget.iOS),
                ("WebGL", BuildTarget.WebGL),
                ("StandaloneWindows64", BuildTarget.StandaloneWindows64),
                ("WSAPlayer", BuildTarget.WSAPlayer),
                ("tvOS", BuildTarget.tvOS),
                ("VisionOS", BuildTarget.VisionOS),
                ("NoTarget", BuildTarget.NoTarget),
            })
            {
                string s = (string)getSuffix.Invoke(null, new object[] { t });
                if (label == "host")
                {
                    string expectedHostSuffix = hostTarget == BuildTarget.StandaloneOSX ? "macos" : "linux";
                    Row("bp.profileSuffix.host", s == expectedHostSuffix ? "match" : s);
                }
                else if (label == "iOS")
                {
                    string expectedIosSuffix = iosInstalled ? "macos" : "";
                    Row("bp.profileSuffix.iOS", s == expectedIosSuffix ? "match" : s);
                }
                else
                {
                    Row("bp.profileSuffix." + label, s ?? "<null>");
                }
            }
        }

        // GetPlaybackEngineDirectory (BuildTargetGroup overloads) & GetBuildToolsDirectory
        string pbHost2 = BuildPipeline.GetPlaybackEngineDirectory(hostTarget, BuildOptions.None, false);
        string pbHost4Match = BuildPipeline.GetPlaybackEngineDirectory(BuildTargetGroup.Standalone, hostTarget, BuildOptions.None, false);
        string pbHost4Mismatch = BuildPipeline.GetPlaybackEngineDirectory(BuildTargetGroup.iOS, hostTarget, BuildOptions.None, false);
        var getToolsDir = typeof(BuildPipeline).GetMethod("GetBuildToolsDirectory", BindingFlags.Static | BindingFlags.NonPublic);
        string toolsHost = getToolsDir != null ? (string)getToolsDir.Invoke(null, new object[] { hostTarget }) : "<missing>";
        Row("bp.playbackDir.matchGroup", $"{!string.IsNullOrEmpty(pbHost4Match)}|{pbHost4Match == pbHost2}");
        Row("bp.playbackDir.mismatchGroup", $"{!string.IsNullOrEmpty(pbHost4Mismatch)}|{pbHost4Mismatch == pbHost2}");
        Row("bp.buildToolsDir.host", $"{toolsHost == Path.Combine(pbHost2, "Tools")}");

        // CompatibilityProfileToClassLibFolder
        var compatMethod = typeof(BuildPipeline).GetMethod("CompatibilityProfileToClassLibFolder", BindingFlags.Static | BindingFlags.NonPublic);
        if (compatMethod != null)
        {
            string jit = (string)compatMethod.Invoke(null, new object[] { ApiCompatibilityLevel.NET_Unity_4_8 });
            string aot = (string)compatMethod.Invoke(null, new object[] { ApiCompatibilityLevel.NET_Standard });
            string bad = "";
            string badLogs = CaptureLogs(() => bad = (string)compatMethod.Invoke(null, new object[] { (ApiCompatibilityLevel)999 }));
            string expectedSuffix = getSuffix != null
                ? (string)getSuffix.Invoke(null, new object[] { EditorUserBuildSettings.activeBuildTarget })
                : "";
            Row("bp.compatProfile.jit", jit == "unityjit-" + expectedSuffix ? "match" : jit);
            Row("bp.compatProfile.aot", aot == "unityaot-" + expectedSuffix ? "match" : aot);
            Row("bp.compatProfile.bad", $"{bad}|{badLogs}");
        }

        // IsBuildPlatformSupported on NoTarget and host target
        var isPlatSup = typeof(BuildPipeline).GetMethod("IsBuildPlatformSupported", BindingFlags.Static | BindingFlags.NonPublic);
        if (isPlatSup != null)
        {
            Row("bp.isPlatSupported.noTarget", isPlatSup.Invoke(null, new object[] { BuildTarget.NoTarget }).ToString());
            Row("bp.isPlatSupported.host", isPlatSup.Invoke(null, new object[] { hostTarget }).ToString());
            Row("bp.isPlatSupported.win64", isPlatSup.Invoke(null, new object[] { BuildTarget.StandaloneWindows64 }).ToString());
        }

        // PostprocessBuildPlayer queries on installed/host/uninstalled targets and Android toggles
        var pbpType = typeof(BuildPipeline).Assembly.GetType("UnityEditor.PostprocessBuildPlayer");
        if (pbpType != null)
        {
            var getExt3 = pbpType.GetMethod("GetExtensionForBuildTarget", BindingFlags.Static | BindingFlags.Public, null, new[] { typeof(BuildTarget), typeof(int), typeof(BuildOptions) }, null);
            var supInstall = pbpType.GetMethod("SupportsInstallInBuildFolder", BindingFlags.Static | BindingFlags.Public);
            var supLz4 = pbpType.GetMethod("SupportsLz4Compression", BindingFlags.Static | BindingFlags.Public, null, new[] { typeof(BuildTarget) }, null);
            foreach (var t in new[] { BuildTarget.Android, BuildTarget.iOS, BuildTarget.StandaloneWindows64, BuildTarget.NoTarget })
            {
                string ext = Try(() => getExt3?.Invoke(null, new object[] { t, 0, BuildOptions.None })?.ToString() ?? "<null>");
                string inst = Try(() => supInstall?.Invoke(null, new object[] { t })?.ToString() ?? "<null>");
                string lz4 = Try(() => supLz4?.Invoke(null, new object[] { t })?.ToString() ?? "<null>");
                if (t == BuildTarget.iOS)
                {
                    string expectedIos = iosInstalled ? "|True|True" : "|False|False";
                    string actualIos = $"{ext}|{inst}|{lz4}";
                    Row("pbp.iOS", actualIos == expectedIos ? "match" : actualIos);
                }
                else
                {
                    Row("pbp." + t, $"{ext}|{inst}|{lz4}");
                }
            }
            string hostExt = Try(() => getExt3?.Invoke(null, new object[] { hostTarget, 0, BuildOptions.None })?.ToString() ?? "<null>");
            string expectedHostExt = hostTarget == BuildTarget.StandaloneOSX ? "app" : "x86_64";
            string hostInst = Try(() => supInstall?.Invoke(null, new object[] { hostTarget })?.ToString() ?? "<null>");
            string hostLz4 = Try(() => supLz4?.Invoke(null, new object[] { hostTarget })?.ToString() ?? "<null>");
            Row("pbp.host", $"{(hostExt == expectedHostExt ? "match" : hostExt)}|{hostInst}|{hostLz4}");
            string hostServerExt = Try(() => getExt3?.Invoke(null, new object[] { hostTarget, 1, BuildOptions.None })?.ToString() ?? "<null>");
            string expectedHostServerExt = hostTarget == BuildTarget.StandaloneOSX ? "" : "x86_64";
            Row("pbp.host.server", hostServerExt == expectedHostServerExt ? "match" : hostServerExt);

            bool prevAab = EditorUserBuildSettings.buildAppBundle;
            bool prevExport = EditorUserBuildSettings.exportAsGoogleAndroidProject;
            try
            {
                EditorUserBuildSettings.exportAsGoogleAndroidProject = false;
                EditorUserBuildSettings.buildAppBundle = true;
                Row("pbp.Android.aab", Try(() => getExt3?.Invoke(null, new object[] { BuildTarget.Android, 0, BuildOptions.None })?.ToString() ?? "<null>"));
                EditorUserBuildSettings.exportAsGoogleAndroidProject = true;
                Row("pbp.Android.export", Try(() => getExt3?.Invoke(null, new object[] { BuildTarget.Android, 0, BuildOptions.None })?.ToString() ?? "<null>"));
            }
            finally
            {
                EditorUserBuildSettings.buildAppBundle = prevAab;
                EditorUserBuildSettings.exportAsGoogleAndroidProject = prevExport;
            }
        }

        // GetCRCForAssetBundle / GetHashForAssetBundle
        string tmpManifest = Path.Combine(Path.GetTempPath(), "unbound_bp_manifest_" + Guid.NewGuid().ToString("N") + ".manifest");
        try
        {
            bool missCrcOk = BuildPipeline.GetCRCForAssetBundle(tmpManifest, out uint missCrc);
            bool missHashOk = BuildPipeline.GetHashForAssetBundle(tmpManifest, out Hash128 missHash);
            Row("bp.manifest.missing", $"{missCrcOk}|{missCrc}|{missHashOk}|{missHash}");

            File.WriteAllText(tmpManifest,
                "ManifestFileVersion: 0\n" +
                "CRC: 3456789012\n" +
                "Hashes:\n" +
                "  AssetFileHash:\n" +
                "    serializedVersion: 2\n" +
                "    Hash: 0123456789abcdef0123456789abcdef\n" +
                "  TypeTreeHash:\n" +
                "    serializedVersion: 2\n" +
                "    Hash: fedcba9876543210fedcba9876543210\n");
            bool okCrc = BuildPipeline.GetCRCForAssetBundle(tmpManifest, out uint crc);
            bool okHash = BuildPipeline.GetHashForAssetBundle(tmpManifest, out Hash128 hash);
            Row("bp.manifest.valid", $"{okCrc}|{crc}|{okHash}|{hash}");

            string noExt = tmpManifest.Substring(0, tmpManifest.Length - ".manifest".Length);
            bool okCrcBundlePath = BuildPipeline.GetCRCForAssetBundle(noExt, out uint crc2);
            bool okHashBundlePath = BuildPipeline.GetHashForAssetBundle(noExt, out Hash128 hash2);
            Row("bp.manifest.fromBundlePath", $"{okCrcBundlePath}|{crc2}|{okHashBundlePath}|{hash2}");
        }
        finally
        {
            try { File.Delete(tmpManifest); } catch { }
        }
    }

    static void RecordEditorUtilityParseMenuName()
    {
        var parseMenu = typeof(EditorUtility).GetMethod("ParseMenuName", BindingFlags.Static | BindingFlags.NonPublic);
        if (parseMenu != null)
        {
            foreach (var (k, v) in new[] {
                ("null", (string)null),
                ("empty", ""),
                ("plain", "File/Save"),
                ("ctrl", "File/Save %s"),
                ("shiftAlt", "Edit/Play #&p"),
                ("underscore", "Tools/Run _g"),
                ("underscoreF1", "Tools/Run _F1"),
                ("caret", "Tools/Run ^b"),
                ("trailingSpace", "Tools/Run %k  "),
                ("trailingOnly", "Tools/Run   "),
                ("leadingAndTrailing", "  Tools/Run  "),
                ("noMod", "Tools/Run fast"),
                ("noSpaceMod", "NoSpace%s"),
                ("modWithExtra", "Tools/Run %s extra"),
                ("bareMod", "Tools/Run %"),
                ("bareUnderscore", "Tools/Run _"),
                ("ampersandInWord", "A&B/Item"),
                ("singleAmp", "Tools/Run &a"),
                ("modBeforeSlash", "Tools/Foo #1/Bar"),
                ("slashSpace", "A / B %#x"),
                ("doubleSpaceMod", "Tools/Run  %g"),
            })
            {
                Row("eu.parseMenu." + k, Try(() => (string)parseMenu.Invoke(null, new object[] { v }) ?? "<null>"));
            }
        }
    }
#endif
}
