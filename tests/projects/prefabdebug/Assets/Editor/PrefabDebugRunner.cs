using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public static class PrefabDebugRunner
{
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

    static string s_OutDir;
    static Queue<Action> s_Steps;
    static int s_WaitTicks;
    static List<string> s_OcEvents;
    static ObjectChangeEvents.ObjectChangeEventsHandler s_OcHandler;

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable("PREFAB_DEBUG_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_OutDir = dir;
        s_Out.Clear();
        s_Steps = new Queue<Action>();
        s_WaitTicks = 0;

        try
        {
            RecordDebugLogs();
            RecordUndoSetSiblingIndex();
            RecordPrefabApis();
            QueueObjectChangeEventSteps();
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            Finish(1);
            return;
        }

        EditorApplication.update += Tick;
    }

    static void Tick()
    {
        if (s_WaitTicks > 0)
        {
            s_WaitTicks--;
            return;
        }
        if (s_Steps == null || s_Steps.Count == 0)
        {
            EditorApplication.update -= Tick;
            Finish(0);
            return;
        }
        try
        {
            var step = s_Steps.Dequeue();
            step();
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            EditorApplication.update -= Tick;
            Finish(1);
        }
    }

    static void Finish(int code)
    {
        if (s_OcHandler != null)
        {
            ObjectChangeEvents.changesPublished -= s_OcHandler;
            s_OcHandler = null;
        }
        try
        {
            if (code == 0 && !string.IsNullOrEmpty(s_OutDir))
            {
                s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
                File.WriteAllText(Path.Combine(s_OutDir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
            }
        }
        finally
        {
            EditorApplication.Exit(code);
        }
    }

    [InitializeOnLoadMethod]
    static void RunInUnbound()
    {
        if (Type.GetType("Unbound.Runtime.Native, UnityEngine.CoreModule") == null) return;
        var dir = Environment.GetEnvironmentVariable("PREFAB_DEBUG_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Record();
    }

    static void RecordDebugLogs()
    {
        var warnMethod = typeof(Debug).GetMethod("LogWarning",
            BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public,
            null, new[] { typeof(string), typeof(string), typeof(int), typeof(int) }, null);
        var buildErrMethod = typeof(Debug).GetMethod("LogPlayerBuildError",
            BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public,
            null, new[] { typeof(string), typeof(string), typeof(int), typeof(int) }, null);

        Emit("dbg.warn4.found", warnMethod != null);
        Emit("dbg.buildErr.found", buildErrMethod != null);

        var received = new List<string>();
        Application.LogCallback onLog = (cond, stack, type) =>
            received.Add($"{type}|{cond}|hasStack={!string.IsNullOrEmpty(stack)}");
        Application.logMessageReceived += onLog;
        try
        {
            if (warnMethod != null)
            {
                received.Clear();
                warnMethod.Invoke(null, new object[] { "hello warn", "Assets/Foo.cs", 12, 3 });
                Emit("dbg.warn4.call", string.Join(";", received));

                received.Clear();
                warnMethod.Invoke(null, new object[] { "warn no file", "", 0, 0 });
                Emit("dbg.warn4.emptyFile", string.Join(";", received));
            }
            if (buildErrMethod != null)
            {
                received.Clear();
                buildErrMethod.Invoke(null, new object[] { "build fail", "Assets/Bar.cs", 42, 7 });
                Emit("dbg.buildErr.call", string.Join(";", received));

                received.Clear();
                buildErrMethod.Invoke(null, new object[] { "build no file", "", 0, 0 });
                Emit("dbg.buildErr.emptyFile", string.Join(";", received));
            }

            // Measure interaction with Debug.unityLogger.logEnabled and custom ILogHandler
            bool prevEnabled = Debug.unityLogger.logEnabled;
            var prevHandler = Debug.unityLogger.logHandler;
            var customHits = new List<string>();
            var customHandler = new CaptureHandler(customHits);
            try
            {
                Debug.unityLogger.logEnabled = false;
                received.Clear();
                if (warnMethod != null) warnMethod.Invoke(null, new object[] { "disabled warn", "Assets/A.cs", 1, 1 });
                Emit("dbg.warn4.loggerDisabled", string.Join(";", received));
                received.Clear();
                if (buildErrMethod != null) buildErrMethod.Invoke(null, new object[] { "disabled err", "Assets/A.cs", 1, 1 });
                Emit("dbg.buildErr.loggerDisabled", string.Join(";", received));

                Debug.unityLogger.logEnabled = true;
                Debug.unityLogger.logHandler = customHandler;
                received.Clear();
                customHits.Clear();
                if (warnMethod != null) warnMethod.Invoke(null, new object[] { "custom warn", "Assets/B.cs", 2, 2 });
                Emit("dbg.warn4.customHandler", $"app={string.Join(";", received)}|custom={string.Join(";", customHits)}");
                received.Clear();
                customHits.Clear();
                if (buildErrMethod != null) buildErrMethod.Invoke(null, new object[] { "custom err", "Assets/B.cs", 2, 2 });
                Emit("dbg.buildErr.customHandler", $"app={string.Join(";", received)}|custom={string.Join(";", customHits)}");
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Debug.unityLogger.logEnabled = prevEnabled;
            }
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
    }

    sealed class CaptureHandler : ILogHandler
    {
        readonly List<string> m_Hits;
        public CaptureHandler(List<string> hits) => m_Hits = hits;
        public void LogFormat(LogType logType, UnityEngine.Object context, string format, params object[] args)
            => m_Hits.Add($"{logType}:{(args != null && args.Length > 0 ? string.Format(format, args) : format)}");
        public void LogException(Exception exception, UnityEngine.Object context)
            => m_Hits.Add("EXC:" + exception.GetType().Name);
    }

    static string ChildrenOrder(Transform parent)
    {
        var names = new List<string>();
        for (int i = 0; i < parent.childCount; i++)
            names.Add(parent.GetChild(i).name);
        return string.Join(",", names);
    }

    static void RecordUndoSetSiblingIndex()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
        Undo.ClearAll();

        var parent = new GameObject("SibParent");
        var a = new GameObject("A");
        var b = new GameObject("B");
        var c = new GameObject("C");
        a.transform.SetParent(parent.transform);
        b.transform.SetParent(parent.transform);
        c.transform.SetParent(parent.transform);

        Emit("undo.sib.null", TryEval(() => { Undo.SetSiblingIndex(null, 0, "NullMove"); return "ok"; }));

        Undo.IncrementCurrentGroup();
        Undo.SetSiblingIndex(c.transform, 0, "Move C First");
        Emit("undo.sib.after0", $"{ChildrenOrder(parent.transform)}|idx={c.transform.GetSiblingIndex()}|group={Undo.GetCurrentGroupName()}");

        Undo.IncrementCurrentGroup();
        Undo.SetSiblingIndex(a.transform, 99, "Move A ClampHi");
        Emit("undo.sib.afterClampHi", $"{ChildrenOrder(parent.transform)}|idx={a.transform.GetSiblingIndex()}|group={Undo.GetCurrentGroupName()}");

        Undo.IncrementCurrentGroup();
        Undo.SetSiblingIndex(b.transform, -5, "Move B ClampLo");
        Emit("undo.sib.afterClampLo", $"{ChildrenOrder(parent.transform)}|idx={b.transform.GetSiblingIndex()}|group={Undo.GetCurrentGroupName()}");

        var undoList = new List<string>();
        var redoList = new List<string>();
        var getRecords = typeof(Undo).GetMethod("GetRecords",
            BindingFlags.Static | BindingFlags.NonPublic,
            null, new[] { typeof(List<string>), typeof(List<string>) }, null);
        if (getRecords != null)
        {
            getRecords.Invoke(null, new object[] { undoList, redoList });
            Emit("undo.sib.records", $"{string.Join(",", undoList)}|{string.Join(",", redoList)}");
        }

        Undo.PerformUndo();
        Emit("undo.sib.undo1", ChildrenOrder(parent.transform));
        Undo.PerformUndo();
        Emit("undo.sib.undo2", ChildrenOrder(parent.transform));
        Undo.PerformUndo();
        Emit("undo.sib.undo3", ChildrenOrder(parent.transform));

        Undo.PerformRedo();
        Emit("undo.sib.redo1", ChildrenOrder(parent.transform));
        Undo.PerformRedo();
        Emit("undo.sib.redo2", ChildrenOrder(parent.transform));
        Undo.PerformRedo();
        Emit("undo.sib.redo3", ChildrenOrder(parent.transform));

        // Root-level sibling index + negative direct SetSiblingIndex on child and root
        var r1 = new GameObject("Root1");
        var r2 = new GameObject("Root2");
        var r3 = new GameObject("Root3");
        int beforeR2 = r2.transform.GetSiblingIndex();
        Undo.IncrementCurrentGroup();
        Undo.SetSiblingIndex(r2.transform, 0, "Move Root2");
        int afterR2 = r2.transform.GetSiblingIndex();
        Undo.PerformUndo();
        int undoneR2 = r2.transform.GetSiblingIndex();
        Emit("undo.sib.root", $"moved={afterR2 == 0}|restored={undoneR2 == beforeR2}");

        // Direct Transform.SetSiblingIndex(-5) on child and scene root
        var dirParent = new GameObject("DirSibParent");
        var d0 = new GameObject("D0"); d0.transform.SetParent(dirParent.transform);
        var d1 = new GameObject("D1"); d1.transform.SetParent(dirParent.transform);
        var d2 = new GameObject("D2"); d2.transform.SetParent(dirParent.transform);
        d0.transform.SetSiblingIndex(-5);
        Emit("undo.sib.directChildNeg", ChildrenOrder(dirParent.transform));

        r1.transform.SetSiblingIndex(0);
        r1.transform.SetSiblingIndex(-5);
        int rootCount = r1.scene.rootCount;
        Emit("undo.sib.directRootNeg", $"idx={r1.transform.GetSiblingIndex()}|last={rootCount - 1}|isLast={r1.transform.GetSiblingIndex() == rootCount - 1}");
    }

    static void QueueObjectChangeEventSteps()
    {
        var getRecords = typeof(Undo).GetMethod("GetRecords",
            BindingFlags.Static | BindingFlags.NonPublic,
            null, new[] { typeof(List<string>), typeof(List<string>) }, null);

        UnityEngine.SceneManagement.Scene cleanScene = default;
        GameObject opParent = null, x0 = null, x1 = null, rootA = null, rootB = null;
        s_OcEvents = new List<string>();
        s_OcHandler = (ref ObjectChangeEventStream stream) =>
        {
            for (int i = 0; i < stream.length; i++)
            {
                var kind = stream.GetEventType(i);
                string detail = kind.ToString();
                if (kind == ObjectChangeKind.ChangeChildrenOrder)
                {
                    stream.GetChangeChildrenOrderEvent(i, out var ev);
                    detail += $"(parentMatch={opParent != null && ev.instanceId == opParent.GetInstanceID()})";
                }
                else if (kind == ObjectChangeKind.ChangeRootOrder)
                {
                    stream.GetChangeRootOrderEvent(i, out var ev);
                    detail += $"(rootMatch={rootB != null && ev.instanceId == rootB.GetInstanceID()})";
                }
                s_OcEvents.Add(detail);
            }
        };

        // Open clean scene, create hierarchy, save scene synchronously (Edit mode before Play mode starts),
        // then wait 2 frames for initial events to drain before subscribing.
        cleanScene = EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
        Undo.ClearAll();
        opParent = new GameObject("OpParent");
        x0 = new GameObject("X0"); x0.transform.SetParent(opParent.transform);
        x1 = new GameObject("X1"); x1.transform.SetParent(opParent.transform);
        rootA = new GameObject("RootA");
        rootB = new GameObject("RootB");
        EditorSceneManager.SaveScene(cleanScene);
        Undo.ClearAll();
        s_WaitTicks = 2;

        // Step 1: Resolve live scene objects (in case Play mode reloaded the saved scene), subscribe & perform No-op Undo.SetSiblingIndex
        s_Steps.Enqueue(() =>
        {
            cleanScene = UnityEngine.SceneManagement.SceneManager.GetActiveScene();
            if (opParent == null) opParent = GameObject.Find("OpParent");
            if (x0 == null && opParent != null) x0 = opParent.transform.Find("X0")?.gameObject;
            if (x1 == null && opParent != null) x1 = opParent.transform.Find("X1")?.gameObject;
            if (rootA == null) rootA = GameObject.Find("RootA");
            if (rootB == null) rootB = GameObject.Find("RootB");

            ObjectChangeEvents.changesPublished += s_OcHandler;
            s_OcEvents.Clear();
            Undo.IncrementCurrentGroup();
            Undo.SetSiblingIndex(x0.transform, 0, "NoOpSib");
            s_WaitTicks = 2;
        });

        // Step 2: Emit No-op result & perform real child move
        s_Steps.Enqueue(() =>
        {
            var noopUndo = new List<string>();
            var noopRedo = new List<string>();
            if (getRecords != null) getRecords.Invoke(null, new object[] { noopUndo, noopRedo });
            Emit("undo.sib.noop", $"dirty={cleanScene.isDirty}|records={string.Join(",", noopUndo)}|oc={string.Join(",", s_OcEvents)}");

            s_OcEvents.Clear();
            Undo.IncrementCurrentGroup();
            Undo.SetSiblingIndex(x1.transform, 0, "RealChildSib");
            s_WaitTicks = 2;
        });

        // Step 3: Emit child move result & perform Undo
        s_Steps.Enqueue(() =>
        {
            Emit("undo.sib.childEvent", $"dirty={cleanScene.isDirty}|oc={string.Join(",", s_OcEvents)}");
            s_OcEvents.Clear();
            Undo.PerformUndo();
            s_WaitTicks = 2;
        });

        // Step 4: Emit child undo result & perform Redo
        s_Steps.Enqueue(() =>
        {
            Emit("undo.sib.childUndoEvent", $"oc={string.Join(",", s_OcEvents)}");
            s_OcEvents.Clear();
            Undo.PerformRedo();
            s_WaitTicks = 2;
        });

        // Step 5: Emit child redo result & perform root move
        s_Steps.Enqueue(() =>
        {
            Emit("undo.sib.childRedoEvent", $"oc={string.Join(",", s_OcEvents)}");
            s_OcEvents.Clear();
            Undo.IncrementCurrentGroup();
            Undo.SetSiblingIndex(rootB.transform, 0, "RealRootSib");
            s_WaitTicks = 2;
        });

        // Step 6: Emit root move result & clean up
        s_Steps.Enqueue(() =>
        {
            Emit("undo.sib.rootEvent", $"oc={string.Join(",", s_OcEvents)}");
            ObjectChangeEvents.changesPublished -= s_OcHandler;
            s_OcHandler = null;
        });
    }

    static string IconDesc(Texture2D tex) => tex == null ? "null" : $"{tex.name}|{tex.width}x{tex.height}";

    static void RecordPrefabApis()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
        Undo.ClearAll();

        // 1. GameObjectStyles
        var stylesType = typeof(PrefabUtility).GetNestedType("GameObjectStyles", BindingFlags.NonPublic | BindingFlags.Public);
        Emit("pf.styles.found", stylesType != null);
        if (stylesType != null)
        {
            var goIcon = stylesType.GetField("gameObjectIcon", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)?.GetValue(null) as Texture2D;
            var pfIcon = stylesType.GetField("prefabIcon", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)?.GetValue(null) as Texture2D;
            Emit("pf.styles.goIcon", IconDesc(goIcon));
            Emit("pf.styles.pfIcon", IconDesc(pfIcon));
        }

        // Create prefab hierarchy:
        // LeafPrefab (plain prefab with PrefabDebugMarker)
        // MidPrefab (contains nested instance of LeafPrefab)
        // TopPrefab (contains nested instance of MidPrefab)
        // VariantOfLeaf (variant of LeafPrefab)
        var leafTmp = new GameObject("LeafRoot");
        leafTmp.AddComponent<PrefabDebugMarker>().value = 10;
        var leafChild = new GameObject("LeafChild");
        leafChild.transform.SetParent(leafTmp.transform);
        var leafAsset = PrefabUtility.SaveAsPrefabAsset(leafTmp, "Assets/Leaf.prefab");
        UnityEngine.Object.DestroyImmediate(leafTmp);

        var midTmp = new GameObject("MidRoot");
        var leafInMid = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset, midTmp.transform);
        leafInMid.name = "NestedLeaf";
        var midAsset = PrefabUtility.SaveAsPrefabAsset(midTmp, "Assets/Mid.prefab");
        UnityEngine.Object.DestroyImmediate(midTmp);

        var topTmp = new GameObject("TopRoot");
        var midInTop = (GameObject)PrefabUtility.InstantiatePrefab(midAsset, topTmp.transform);
        midInTop.name = "NestedMid";
        var topAsset = PrefabUtility.SaveAsPrefabAsset(topTmp, "Assets/Top.prefab");
        UnityEngine.Object.DestroyImmediate(topTmp);

        var varTmp = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset);
        varTmp.GetComponent<PrefabDebugMarker>().value = 20;
        var varAsset = PrefabUtility.SaveAsPrefabAsset(varTmp, "Assets/LeafVariant.prefab");
        UnityEngine.Object.DestroyImmediate(varTmp);

        var otherTmp = new GameObject("OtherRoot");
        var otherAsset = PrefabUtility.SaveAsPrefabAsset(otherTmp, "Assets/Other.prefab");
        UnityEngine.Object.DestroyImmediate(otherTmp);

        // Regular prefab nesting a Variant prefab (OuterWithVar -> NestedLeafVar)
        var outerVarTmp = new GameObject("OuterWithVarRoot");
        var nestedVar = (GameObject)PrefabUtility.InstantiatePrefab(varAsset, outerVarTmp.transform);
        nestedVar.name = "NestedLeafVar";
        var outerVarAsset = PrefabUtility.SaveAsPrefabAsset(outerVarTmp, "Assets/OuterWithVar.prefab");
        UnityEngine.Object.DestroyImmediate(outerVarTmp);

        // Variant of Top (VarOfTop -> NestedMid -> NestedLeaf)
        var varTopTmp = (GameObject)PrefabUtility.InstantiatePrefab(topAsset);
        var varTopAsset = PrefabUtility.SaveAsPrefabAsset(varTopTmp, "Assets/VarOfTop.prefab");
        UnityEngine.Object.DestroyImmediate(varTopTmp);

        // Plain root holding a nested prefab with an unrecorded MonoBehaviour edit
        var plainNestedTmp = new GameObject("PlainNestedRoot");
        var nestedEdited = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset, plainNestedTmp.transform);
        nestedEdited.GetComponent<PrefabDebugMarker>().value = 77;
        var plainNestedAsset = PrefabUtility.SaveAsPrefabAsset(plainNestedTmp, "Assets/PlainNestedEdited.prefab");
        UnityEngine.Object.DestroyImmediate(plainNestedTmp);
        Emit("pf.save.plainNestedVal", plainNestedAsset.transform.GetChild(0).GetComponent<PrefabDebugMarker>().value);

        // SaveAsPrefabAssetAndConnect with unrecorded nested MonoBehaviour edit
        var plainNestedConnTmp = new GameObject("PlainNestedConnRoot");
        var nestedConnEdited = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset, plainNestedConnTmp.transform);
        nestedConnEdited.GetComponent<PrefabDebugMarker>().value = 88;
        var plainNestedConnAsset = PrefabUtility.SaveAsPrefabAssetAndConnect(plainNestedConnTmp, "Assets/PlainNestedConnEdited.prefab", InteractionMode.AutomatedAction);
        UnityEngine.Object.DestroyImmediate(plainNestedConnTmp);
        Emit("pf.save.connectPlainNestedVal", plainNestedConnAsset.transform.GetChild(0).GetComponent<PrefabDebugMarker>().value);

        // 2. GetIconForGameObject
        var modelAsset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Cube.obj");
        var instModel = modelAsset != null ? (GameObject)PrefabUtility.InstantiatePrefab(modelAsset) : null;
        var plainGo = new GameObject("PlainGo");
        var instLeaf = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset);
        var instTop = (GameObject)PrefabUtility.InstantiatePrefab(topAsset);
        var instVar = (GameObject)PrefabUtility.InstantiatePrefab(varAsset);
        var instOuterVar = (GameObject)PrefabUtility.InstantiatePrefab(outerVarAsset);
        var instVarTop = (GameObject)PrefabUtility.InstantiatePrefab(varTopAsset);

        Emit("pf.icon.null", TryEval(() => IconDesc(PrefabUtility.GetIconForGameObject(null))));
        Emit("pf.icon.plain", IconDesc(PrefabUtility.GetIconForGameObject(plainGo)));
        Emit("pf.icon.leafAsset", IconDesc(PrefabUtility.GetIconForGameObject(leafAsset)));
        Emit("pf.icon.varAsset", IconDesc(PrefabUtility.GetIconForGameObject(varAsset)));
        Emit("pf.icon.modelAsset", modelAsset != null ? IconDesc(PrefabUtility.GetIconForGameObject(modelAsset)) : "missing");
        Emit("pf.icon.modelInst", instModel != null ? IconDesc(PrefabUtility.GetIconForGameObject(instModel)) : "missing");
        Emit("pf.icon.instLeaf", IconDesc(PrefabUtility.GetIconForGameObject(instLeaf)));
        Emit("pf.icon.instLeafChild", IconDesc(PrefabUtility.GetIconForGameObject(instLeaf.transform.GetChild(0).gameObject)));
        Emit("pf.icon.instVar", IconDesc(PrefabUtility.GetIconForGameObject(instVar)));
        Emit("pf.icon.nestedMid", IconDesc(PrefabUtility.GetIconForGameObject(instTop.transform.GetChild(0).gameObject)));
        Emit("pf.icon.nestedVarInReg", IconDesc(PrefabUtility.GetIconForGameObject(instOuterVar.transform.GetChild(0).gameObject)));
        Emit("pf.icon.nestedRegInVar", IconDesc(PrefabUtility.GetIconForGameObject(instVarTop.transform.GetChild(0).gameObject)));

        // 3. CheckIfAddingPrefabWouldResultInCyclicNesting
        var cyclicMethod = typeof(PrefabUtility).GetMethod("CheckIfAddingPrefabWouldResultInCyclicNesting",
            BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        Emit("pf.cyclic.found", cyclicMethod != null);
        if (cyclicMethod != null)
        {
            string Cyclic(UnityEngine.Object target, UnityEngine.Object added) =>
                TryEval(() => cyclicMethod.Invoke(null, new object[] { target, added }));

            Emit("pf.cyclic.plainTarget", Cyclic(plainGo, leafAsset));
            Emit("pf.cyclic.plainAdded", Cyclic(leafAsset, plainGo));
            Emit("pf.cyclic.self", Cyclic(leafAsset, leafAsset));
            Emit("pf.cyclic.unrelated", Cyclic(leafAsset, otherAsset));
            // Mid contains Leaf -> adding Mid to Leaf is cyclic; adding Leaf to Mid is NOT cyclic
            Emit("pf.cyclic.directYes", Cyclic(leafAsset, midAsset));
            Emit("pf.cyclic.directNo", Cyclic(midAsset, leafAsset));
            // Top contains Mid contains Leaf -> adding Top to Leaf is cyclic; Leaf to Top is NOT cyclic
            Emit("pf.cyclic.transYes", Cyclic(leafAsset, topAsset));
            Emit("pf.cyclic.transNo", Cyclic(topAsset, leafAsset));
            // LeafVariant derives from Leaf -> adding LeafVariant to Leaf is cyclic; adding Leaf to LeafVariant is NOT cyclic
            Emit("pf.cyclic.varYes", Cyclic(leafAsset, varAsset));
            Emit("pf.cyclic.varNo", Cyclic(varAsset, leafAsset));
            // Child object inside prefab asset as argument
            Emit("pf.cyclic.childTarget", Cyclic(leafAsset.transform.GetChild(0).gameObject, midAsset));
            Emit("pf.cyclic.childAdded", Cyclic(leafAsset, midAsset.transform.GetChild(0).gameObject));
            // Component inside prefab asset
            Emit("pf.cyclic.compTarget", Cyclic(leafAsset.GetComponent<PrefabDebugMarker>(), midAsset));
            // Scene prefab instance arguments
            Emit("pf.cyclic.instTarget", Cyclic(instLeaf, midAsset));
            Emit("pf.cyclic.instAdded", Cyclic(leafAsset, instLeaf));
        }

        // 4. HasPrefabInstanceAnyOverrides
        Emit("pf.hasOv.null", TryEval(() => PrefabUtility.HasPrefabInstanceAnyOverrides(null, false)));
        Emit("pf.hasOv.plain", TryEval(() => PrefabUtility.HasPrefabInstanceAnyOverrides(plainGo, false)));
        Emit("pf.hasOv.asset", TryEval(() => PrefabUtility.HasPrefabInstanceAnyOverrides(leafAsset, false)));
        Emit("pf.hasOv.freshFalse", PrefabUtility.HasPrefabInstanceAnyOverrides(instLeaf, false));
        Emit("pf.hasOv.freshTrue", PrefabUtility.HasPrefabInstanceAnyOverrides(instLeaf, true));
        Emit("pf.hasOv.child", TryEval(() => PrefabUtility.HasPrefabInstanceAnyOverrides(instLeaf.transform.GetChild(0).gameObject, false)));

        // Property override (value changed + recorded)
        instLeaf.GetComponent<PrefabDebugMarker>().value = 999;
        PrefabUtility.RecordPrefabInstancePropertyModifications(instLeaf.GetComponent<PrefabDebugMarker>());
        Emit("pf.hasOv.propModFalse", PrefabUtility.HasPrefabInstanceAnyOverrides(instLeaf, false));
        Emit("pf.hasOv.propModTrue", PrefabUtility.HasPrefabInstanceAnyOverrides(instLeaf, true));
        Emit("pf.hasOv.childModFalse", PrefabUtility.HasPrefabInstanceAnyOverrides(instLeaf.transform.GetChild(0).gameObject, false));
        Emit("pf.hasOv.childModTrue", PrefabUtility.HasPrefabInstanceAnyOverrides(instLeaf.transform.GetChild(0).gameObject, true));

        // Added GameObject override on fresh instance
        var instAddGo = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset);
        var addedChild = new GameObject("ExtraChild");
        addedChild.transform.SetParent(instAddGo.transform);
        Emit("pf.hasOv.addGoFalse", PrefabUtility.HasPrefabInstanceAnyOverrides(instAddGo, false));
        Emit("pf.hasOv.addGoTrue", PrefabUtility.HasPrefabInstanceAnyOverrides(instAddGo, true));

        // Added Component override on fresh instance
        var instAddComp = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset);
        instAddComp.AddComponent<BoxCollider>();
        Emit("pf.hasOv.addCompFalse", PrefabUtility.HasPrefabInstanceAnyOverrides(instAddComp, false));

        // Removed Component override on fresh instance
        var instRemComp = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset);
        UnityEngine.Object.DestroyImmediate(instRemComp.GetComponent<PrefabDebugMarker>());
        Emit("pf.hasOv.remCompFalse", PrefabUtility.HasPrefabInstanceAnyOverrides(instRemComp, false));

        // Nested prefab root overrides: outer-only vs inner-only
        var instTopOv = (GameObject)PrefabUtility.InstantiatePrefab(topAsset);
        var nestedMidOv = instTopOv.transform.GetChild(0).gameObject;
        Emit("pf.hasOv.nestedClean", $"f={PrefabUtility.HasPrefabInstanceAnyOverrides(nestedMidOv, false)}|t={PrefabUtility.HasPrefabInstanceAnyOverrides(nestedMidOv, true)}");
        instTopOv.AddComponent<BoxCollider>();
        Emit("pf.hasOv.nestedOuterOnly", $"topF={PrefabUtility.HasPrefabInstanceAnyOverrides(instTopOv, false)}|midF={PrefabUtility.HasPrefabInstanceAnyOverrides(nestedMidOv, false)}|midT={PrefabUtility.HasPrefabInstanceAnyOverrides(nestedMidOv, true)}");
        Emit("pf.hasOv.nestedChildOuter", PrefabUtility.HasPrefabInstanceAnyOverrides(nestedMidOv.transform.GetChild(0).gameObject, false));
        var instTopOv2 = (GameObject)PrefabUtility.InstantiatePrefab(topAsset);
        var nestedMidOv2 = instTopOv2.transform.GetChild(0).gameObject;
        nestedMidOv2.AddComponent<SphereCollider>();
        Emit("pf.hasOv.nestedInnerOnly", $"topF={PrefabUtility.HasPrefabInstanceAnyOverrides(instTopOv2, false)}|midF={PrefabUtility.HasPrefabInstanceAnyOverrides(nestedMidOv2, false)}");

        // 5. UnpackPrefabInstance & UnpackPrefabInstanceAndReturnNewOutermostRoots & callbacks
        var events = new List<string>();
        Action<GameObject, PrefabUnpackMode> onUnpacking = (go, m) =>
            events.Add($"unpacking:{go.name}:{m}:part={PrefabUtility.IsPartOfPrefabInstance(go)}");
        Action<GameObject, PrefabUnpackMode> onUnpacked = (go, m) =>
            events.Add($"unpacked:{go.name}:{m}:part={PrefabUtility.IsPartOfPrefabInstance(go)}");
        PrefabUtility.prefabInstanceUnpacking += onUnpacking;
        PrefabUtility.prefabInstanceUnpacked += onUnpacked;
        try
        {
            // Error cases
            Emit("pf.unpack.null", TryEval(() => { PrefabUtility.UnpackPrefabInstance(null, PrefabUnpackMode.OutermostRoot, InteractionMode.AutomatedAction); return "ok"; }));
            Emit("pf.unpack.plain", TryEval(() => { PrefabUtility.UnpackPrefabInstance(plainGo, PrefabUnpackMode.OutermostRoot, InteractionMode.AutomatedAction); return "ok"; }));
            Emit("pf.unpack.asset", TryEval(() => { PrefabUtility.UnpackPrefabInstance(leafAsset, PrefabUnpackMode.OutermostRoot, InteractionMode.AutomatedAction); return "ok"; }));
            Emit("pf.unpack.nonRoot", TryEval(() => { PrefabUtility.UnpackPrefabInstance(instTop.transform.GetChild(0).gameObject, PrefabUnpackMode.OutermostRoot, InteractionMode.AutomatedAction); return "ok"; }));

            // OutermostRoot unpack on Top (Top -> NestedMid -> NestedLeaf)
            events.Clear();
            var newRoots = PrefabUtility.UnpackPrefabInstanceAndReturnNewOutermostRoots(instTop, PrefabUnpackMode.OutermostRoot);
            var nestedMidGo = instTop.transform.GetChild(0).gameObject;
            var nestedLeafGo = nestedMidGo.transform.GetChild(0).gameObject;
            Emit("pf.unpack.outer.roots", string.Join(",", newRoots.Select(r => r.name)));
            Emit("pf.unpack.outer.state",
                $"topPart={PrefabUtility.IsPartOfPrefabInstance(instTop)}|" +
                $"midPart={PrefabUtility.IsPartOfPrefabInstance(nestedMidGo)}|" +
                $"midOutermost={PrefabUtility.IsOutermostPrefabInstanceRoot(nestedMidGo)}|" +
                $"leafPart={PrefabUtility.IsPartOfPrefabInstance(nestedLeafGo)}|" +
                $"leafOutermost={PrefabUtility.IsOutermostPrefabInstanceRoot(nestedLeafGo)}");
            Emit("pf.unpack.outer.events", string.Join(";", events));

            // Completely unpack on second Top instance
            var instTop2 = (GameObject)PrefabUtility.InstantiatePrefab(topAsset);
            events.Clear();
            var compRoots = PrefabUtility.UnpackPrefabInstanceAndReturnNewOutermostRoots(instTop2, PrefabUnpackMode.Completely);
            var mid2 = instTop2.transform.GetChild(0).gameObject;
            var leaf2 = mid2.transform.GetChild(0).gameObject;
            Emit("pf.unpack.comp.roots", string.Join(",", compRoots.Select(r => r.name)));
            Emit("pf.unpack.comp.state",
                $"topPart={PrefabUtility.IsPartOfPrefabInstance(instTop2)}|" +
                $"midPart={PrefabUtility.IsPartOfPrefabInstance(mid2)}|" +
                $"leafPart={PrefabUtility.IsPartOfPrefabInstance(leaf2)}|" +
                $"leafMarkerPart={PrefabUtility.IsPartOfPrefabInstance(leaf2.GetComponent<PrefabDebugMarker>())}");
            Emit("pf.unpack.comp.events", string.Join(";", events));

            // UnpackPrefabInstance with AutomatedAction on instVar + check retained overrides and return value
            events.Clear();
            var varRoots = PrefabUtility.UnpackPrefabInstanceAndReturnNewOutermostRoots(instVar, PrefabUnpackMode.OutermostRoot);
            var varMods = PrefabUtility.GetPropertyModifications(instVar) ?? Array.Empty<PropertyModification>();
            bool hasValueMod = varMods.Any(m => m.propertyPath == "value" && m.value == "20");
            Emit("pf.unpack.var.state",
                $"part={PrefabUtility.IsPartOfPrefabInstance(instVar)}|" +
                $"val={instVar.GetComponent<PrefabDebugMarker>().value}|" +
                $"roots={string.Join(",", varRoots.Select(r => r.name))}|" +
                $"hasOvF={PrefabUtility.HasPrefabInstanceAnyOverrides(instVar, false)}|" +
                $"hasOvT={PrefabUtility.HasPrefabInstanceAnyOverrides(instVar, true)}|" +
                $"hasValMod={hasValueMod}");
            Emit("pf.unpack.var.events", string.Join(";", events));

            // Direct UnpackPrefabInstanceAndReturnNewOutermostRoots on plainGo: check event order
            events.Clear();
            var plainDirectErr = TryEval(() => PrefabUtility.UnpackPrefabInstanceAndReturnNewOutermostRoots(plainGo, PrefabUnpackMode.OutermostRoot));
            Emit("pf.unpack.plainDirect", $"err={plainDirectErr}|events={string.Join(";", events)}");

            // UnpackPrefabInstance with AutomatedAction vs UserAction on a CLEAN saved scene + Undo/Redo
            var cleanUnpackScene = EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity", OpenSceneMode.Single);
            var instTopAuto = (GameObject)PrefabUtility.InstantiatePrefab(topAsset);
            var instTopUser = (GameObject)PrefabUtility.InstantiatePrefab(topAsset);
            var midUser = instTopUser.transform.GetChild(0).gameObject;
            EditorSceneManager.SaveScene(cleanUnpackScene);
            Undo.ClearAll();

            PrefabUtility.UnpackPrefabInstance(instTopAuto, PrefabUnpackMode.OutermostRoot, InteractionMode.AutomatedAction);
            Emit("pf.unpack.autoClean", $"dirty={cleanUnpackScene.isDirty}|topPart={PrefabUtility.IsPartOfPrefabInstance(instTopAuto)}");
            EditorSceneManager.SaveScene(cleanUnpackScene);

            Undo.ClearAll();
            Undo.IncrementCurrentGroup();
            PrefabUtility.UnpackPrefabInstance(instTopUser, PrefabUnpackMode.OutermostRoot, InteractionMode.UserAction);
            bool afterUnpackTop = PrefabUtility.IsPartOfPrefabInstance(instTopUser);
            bool afterUnpackMidOut = PrefabUtility.IsOutermostPrefabInstanceRoot(midUser);
            bool dirtyAfterUserUnpack = cleanUnpackScene.isDirty;
            Undo.PerformUndo();
            bool afterUndoTop = PrefabUtility.IsPartOfPrefabInstance(instTopUser);
            bool afterUndoMidOut = PrefabUtility.IsOutermostPrefabInstanceRoot(midUser);
            Undo.PerformRedo();
            bool afterRedoTop = PrefabUtility.IsPartOfPrefabInstance(instTopUser);
            bool afterRedoMidOut = PrefabUtility.IsOutermostPrefabInstanceRoot(midUser);
            Emit("pf.unpack.userAction",
                $"unpack={afterUnpackTop}/{afterUnpackMidOut}|" +
                $"undo={afterUndoTop}/{afterUndoMidOut}|" +
                $"redo={afterRedoTop}/{afterRedoMidOut}|" +
                $"dirty={dirtyAfterUserUnpack}");

            // UnpackAllInstancesOfPrefab on leafAsset (with 2 fresh instances)
            var u1 = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset);
            var u2 = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset);
            PrefabUtility.UnpackAllInstancesOfPrefab(leafAsset, PrefabUnpackMode.Completely, InteractionMode.AutomatedAction);
            Emit("pf.unpackAll.state", $"u1={PrefabUtility.IsPartOfPrefabInstance(u1)}|u2={PrefabUtility.IsPartOfPrefabInstance(u2)}");
        }
        finally
        {
            PrefabUtility.prefabInstanceUnpacking -= onUnpacking;
            PrefabUtility.prefabInstanceUnpacked -= onUnpacked;
        }
    }
}
