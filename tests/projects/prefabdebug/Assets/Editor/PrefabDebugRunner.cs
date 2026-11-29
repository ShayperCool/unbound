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

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable("PREFAB_DEBUG_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        int code = 0;
        try
        {
            RecordDebugLogs();
            RecordUndoSetSiblingIndex();
            RecordPrefabApis();

            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            code = 1;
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
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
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

        // Root-level sibling index
        var r1 = new GameObject("Root1");
        var r2 = new GameObject("Root2");
        int beforeR2 = r2.transform.GetSiblingIndex();
        Undo.IncrementCurrentGroup();
        Undo.SetSiblingIndex(r2.transform, 0, "Move Root2");
        int afterR2 = r2.transform.GetSiblingIndex();
        Undo.PerformUndo();
        int undoneR2 = r2.transform.GetSiblingIndex();
        Emit("undo.sib.root", $"moved={afterR2 == 0}|restored={undoneR2 == beforeR2}");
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

        // 2. GetIconForGameObject
        var plainGo = new GameObject("PlainGo");
        var instLeaf = (GameObject)PrefabUtility.InstantiatePrefab(leafAsset);
        var instTop = (GameObject)PrefabUtility.InstantiatePrefab(topAsset);
        var instVar = (GameObject)PrefabUtility.InstantiatePrefab(varAsset);

        Emit("pf.icon.null", TryEval(() => IconDesc(PrefabUtility.GetIconForGameObject(null))));
        Emit("pf.icon.plain", IconDesc(PrefabUtility.GetIconForGameObject(plainGo)));
        Emit("pf.icon.leafAsset", IconDesc(PrefabUtility.GetIconForGameObject(leafAsset)));
        Emit("pf.icon.instLeaf", IconDesc(PrefabUtility.GetIconForGameObject(instLeaf)));
        Emit("pf.icon.instLeafChild", IconDesc(PrefabUtility.GetIconForGameObject(instLeaf.transform.GetChild(0).gameObject)));
        Emit("pf.icon.instVar", IconDesc(PrefabUtility.GetIconForGameObject(instVar)));
        Emit("pf.icon.nestedMid", IconDesc(PrefabUtility.GetIconForGameObject(instTop.transform.GetChild(0).gameObject)));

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

            // UnpackPrefabInstance with AutomatedAction on instVar
            events.Clear();
            PrefabUtility.UnpackPrefabInstance(instVar, PrefabUnpackMode.OutermostRoot, InteractionMode.AutomatedAction);
            Emit("pf.unpack.var.state", $"part={PrefabUtility.IsPartOfPrefabInstance(instVar)}|val={instVar.GetComponent<PrefabDebugMarker>().value}");
            Emit("pf.unpack.var.events", string.Join(";", events));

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
