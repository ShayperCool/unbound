using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Events;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

public class SelProbeAsset : ScriptableObject { }

public static class EditorAppSelectionProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();
    const BindingFlags k_AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

    [MenuItem("ProbeMenu/EnabledItem")]
    static void MenuEnabled() { }

    [MenuItem("ProbeMenu/EnabledItem", true)]
    static bool MenuEnabledValidate() => true;

    [MenuItem("ProbeMenu/DisabledItem")]
    static void MenuDisabled() { }

    [MenuItem("ProbeMenu/DisabledItem", true)]
    static bool MenuDisabledValidate() => false;

    [MenuItem("ProbeMenu/PlainItem")]
    static void MenuPlain() { }

    [MenuItem("ProbeMenu/HotkeyItem %#k")]
    static void MenuHotkey() { }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("EDITORAPPSELECTION_PROBE_OUT");
        if (string.IsNullOrEmpty(output)) return;
        try { Record(output); }
        catch (Exception e)
        {
            Row("probe.error", e.ToString());
            Finish(output);
        }
    }

    static void Finish(string output)
    {
        s_Rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(output);
        File.WriteAllText(Path.Combine(output, "values.jsonl"), s_Rows.ToString());
        EditorApplication.Exit(0);
    }

    static void Record(string output)
    {
        RecordSelectionMetaAndSetters();
        RecordSelectionDestroyedEvents();
        RecordSelectionModesAndDeepGuids();
        RecordEditorAppCallbacks();
        RecordEditorAppQueriesAndMenu();
        RecordEditorAppSceneWrappers();
        RecordDeferredSelectionChecks(output);
    }

    static void RecordSelectionMetaAndSetters()
    {
        var sel = typeof(Selection);
        var setWithObj = sel.GetMethod("SetSelectionWithActiveObject", k_AnyStatic);
        var setWithId = sel.GetMethod("SetSelectionWithActiveInstanceID", k_AnyStatic);
        var setFullObj = sel.GetMethod("SetFullSelection", k_AnyStatic);
        var setFullId = sel.GetMethod("SetFullSelectionByID", k_AnyStatic);
        var setSelArr = sel.GetMethod("SetSelection", k_AnyStatic, null, new[] { typeof(Object[]), typeof(Object), typeof(Object), typeof(DataMode) }, null);
        var setSelOne = sel.GetMethod("SetSelection", k_AnyStatic, null, new[] { typeof(Object), typeof(Object), typeof(DataMode) }, null);
        var updateMeta = sel.GetMethod("UpdateSelectionMetaData", k_AnyStatic);
        var dataModeProp = sel.GetProperty("dataModeHint", k_AnyStatic);
        var ctxIdProp = sel.GetProperty("activeContextInstanceID", k_AnyStatic);
        var postMetaEvt = sel.GetEvent("postProcessSelectionMetadata", k_AnyStatic);

        var a = new GameObject("A");
        var b = new GameObject("B");
        var c = new GameObject("C");
        var ctx = new GameObject("Ctx");
        var comp = a.AddComponent<BoxCollider>();
        var dead = new GameObject("Dead");
        int aId = a.GetInstanceID(), bId = b.GetInstanceID(), cId = c.GetInstanceID(), ctxId = ctx.GetInstanceID();
        int compId = comp.GetInstanceID(), deadId = dead.GetInstanceID();
        Object.DestroyImmediate(dead);

        string IdName(int id) => id == aId ? "A" : id == bId ? "B" : id == cId ? "C"
            : id == ctxId ? "Ctx" : id == compId ? "Comp" : id == deadId ? "Dead"
            : id == 0 ? "0" : "other";
        string ObjName(Object o) => o == null ? "null" : IdName(o.GetInstanceID());

        int postMetaCount = 0;
        Action postMetaHandler = () => postMetaCount++;
        postMetaEvt.GetAddMethod(true).Invoke(null, new object[] { postMetaHandler });

        void Snap(string key, Func<string> op)
        {
            int before = postMetaCount;
            string res = op();
            var ids = string.Join(",", Selection.instanceIDs.Select(IdName));
            var dm = (DataMode)dataModeProp.GetValue(null);
            int curCtxId = (int)ctxIdProp.GetValue(null);
            Row("sel." + key, res + "|ids=" + ids + "|active=" + IdName(Selection.activeInstanceID)
                + "|activeObj=" + ObjName(Selection.activeObject)
                + "|ctx=" + IdName(curCtxId) + "|ctxObj=" + ObjName(Selection.activeContext)
                + "|dm=" + dm + "|postMeta=" + (postMetaCount - before));
        }

        string Run(Action fn)
        {
            try { fn(); return "ok"; }
            catch (TargetInvocationException tie) { return "ex:" + (tie.InnerException ?? tie).GetType().Name; }
            catch (Exception e) { return "ex:" + e.GetType().Name; }
        }

        try
        {
            Selection.objects = Array.Empty<Object>();
            Snap("init", () => "ok");

            Snap("withObj.inList", () => Run(() => setWithObj.Invoke(null, new object[] { new Object[] { a, b }, b })));
            Snap("withObj.notInList", () => Run(() => setWithObj.Invoke(null, new object[] { new Object[] { a, b }, c })));
            Snap("withObj.activeNull", () => Run(() => setWithObj.Invoke(null, new object[] { new Object[] { a, b }, null })));
            Snap("withObj.nullArr", () => Run(() => setWithObj.Invoke(null, new object[] { null, a })));
            Snap("withObj.dupsNulls", () => Run(() => setWithObj.Invoke(null, new object[] { new Object[] { a, null, a, b }, b })));
            Snap("withObj.compActive", () => Run(() => setWithObj.Invoke(null, new object[] { new Object[] { a, b }, comp })));
            Snap("withObj.empty", () => Run(() => setWithObj.Invoke(null, new object[] { Array.Empty<Object>(), null })));

            Snap("withId.nullArr", () => Run(() => setWithId.Invoke(null, new object[] { null, aId })));
            Snap("withId.inList", () => Run(() => setWithId.Invoke(null, new object[] { new[] { aId, bId }, bId })));
            Snap("withId.notInList", () => Run(() => setWithId.Invoke(null, new object[] { new[] { aId, bId }, cId })));
            Snap("withId.activeZero", () => Run(() => setWithId.Invoke(null, new object[] { new[] { aId, bId }, 0 })));
            Snap("withId.rawZeroDead", () => Run(() => setWithId.Invoke(null, new object[] { new[] { 0, deadId, aId, aId }, deadId })));
            Snap("withId.emptyWithActive", () => Run(() => setWithId.Invoke(null, new object[] { Array.Empty<int>(), aId })));

            Snap("fullObj.basic", () => Run(() => setFullObj.Invoke(null, new object[] { new Object[] { a, b }, b, ctx, DataMode.Runtime })));
            Snap("fullObj.nullArr", () => Run(() => setFullObj.Invoke(null, new object[] { null, a, ctx, DataMode.Authoring })));
            Snap("fullObj.compActive", () => Run(() => setFullObj.Invoke(null, new object[] { new Object[] { a, b }, comp, ctx, DataMode.Mixed })));

            Snap("fullId.nullArr", () => Run(() => setFullId.Invoke(null, new object[] { null, aId, ctxId, DataMode.Authoring })));
            Snap("fullId.basic", () => Run(() => setFullId.Invoke(null, new object[] { new[] { aId, bId }, bId, ctxId, DataMode.Authoring })));
            Snap("fullId.same", () => Run(() => setFullId.Invoke(null, new object[] { new[] { aId, bId }, bId, ctxId, DataMode.Authoring })));
            Snap("fullId.diffDm", () => Run(() => setFullId.Invoke(null, new object[] { new[] { aId, bId }, bId, ctxId, DataMode.Runtime })));
            Snap("fullId.diffCtx", () => Run(() => setFullId.Invoke(null, new object[] { new[] { aId, bId }, bId, cId, DataMode.Runtime })));

            Snap("setSel.arr", () => Run(() => setSelArr.Invoke(null, new object[] { new Object[] { a, c }, c, ctx, DataMode.Mixed })));
            Snap("setSel.oneObj", () => Run(() => setSelOne.Invoke(null, new object[] { b, ctx, DataMode.Authoring })));
            Snap("setSel.oneComp", () => Run(() => setSelOne.Invoke(null, new object[] { comp, ctx, DataMode.Runtime })));
            Snap("setSel.oneNull", () => Run(() => setSelOne.Invoke(null, new object[] { null, ctx, DataMode.Mixed })));

            // UpdateSelectionMetaData
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, null, DataMode.Disabled });
            Snap("updateMeta.setBoth", () => Run(() => updateMeta.Invoke(null, new object[] { ctx, DataMode.Runtime })));
            Snap("updateMeta.same", () => Run(() => updateMeta.Invoke(null, new object[] { ctx, DataMode.Runtime })));
            Snap("updateMeta.clearCtx", () => Run(() => updateMeta.Invoke(null, new object[] { null, DataMode.Authoring })));

            // Check whether standard setters reset dataModeHint
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, ctx, DataMode.Runtime });
            Snap("dm.afterObjects", () => Run(() => Selection.objects = new Object[] { a, c }));
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, ctx, DataMode.Runtime });
            Snap("dm.afterIds", () => Run(() => Selection.instanceIDs = new[] { aId, cId }));
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, ctx, DataMode.Runtime });
            Snap("dm.afterActiveObj", () => Run(() => Selection.activeObject = c));
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, ctx, DataMode.Runtime });
            Snap("dm.afterActiveIdSameBoth", () => Run(() => Selection.activeInstanceID = aId));
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, null, DataMode.Runtime });
            Snap("dm.afterActiveIdSameDmOnly", () => Run(() => Selection.activeInstanceID = aId));
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, ctx, DataMode.Disabled });
            Snap("dm.afterActiveIdSameCtxOnly", () => Run(() => Selection.activeInstanceID = aId));
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, null, DataMode.Disabled });
            Snap("dm.afterActiveIdSameNeither", () => Run(() => Selection.activeInstanceID = aId));
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, ctx, DataMode.Runtime });
            Snap("dm.afterSetCtx", () => Run(() => Selection.SetActiveObjectWithContext(a, c)));
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, ctx, DataMode.Runtime });
            Snap("dm.afterWithObj", () => Run(() => setWithObj.Invoke(null, new object[] { new Object[] { a, b }, b })));

            // Add / Remove effect on dataModeHint
            var addObj = sel.GetMethod("Add", k_AnyStatic, null, new[] { typeof(Object) }, null);
            var remObj = sel.GetMethod("Remove", k_AnyStatic, null, new[] { typeof(Object) }, null);
            setFullObj.Invoke(null, new object[] { new Object[] { a }, a, ctx, DataMode.Runtime });
            Snap("dm.afterAdd", () => Run(() => addObj.Invoke(null, new object[] { b })));
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, ctx, DataMode.Runtime });
            Snap("dm.afterRemove", () => Run(() => remObj.Invoke(null, new object[] { b })));

            // Undo with SetFullSelection / UpdateSelectionMetaData
            Undo.ClearAll();
            setFullObj.Invoke(null, new object[] { new Object[] { a }, a, ctx, DataMode.Authoring });
            Undo.IncrementCurrentGroup();
            setFullObj.Invoke(null, new object[] { new Object[] { b }, b, c, DataMode.Runtime });
            Undo.IncrementCurrentGroup();
            Snap("undo.afterFull", () => Run(() => Undo.PerformUndo()));

            // Context destroyed -> activeContextInstanceID and subsequent same-active set
            setFullObj.Invoke(null, new object[] { new Object[] { a, b }, a, ctx, DataMode.Runtime });
            Snap("ctx.destroy", () => Run(() => Object.DestroyImmediate(ctx)));
            Snap("ctx.destroyThenSameActive", () => Run(() => Selection.activeInstanceID = aId));

            // Unloaded asset as context -> activeContextInstanceID
            const string ctxAssetPath = "Assets/SelCtxAsset.asset";
            var ctxAsset = ScriptableObject.CreateInstance<SelProbeAsset>();
            AssetDatabase.CreateAsset(ctxAsset, ctxAssetPath);
            AssetDatabase.SaveAssets();
            int ctxAssetId = ctxAsset.GetInstanceID();
            setFullObj.Invoke(null, new object[] { new Object[] { a }, a, ctxAsset, DataMode.Authoring });
            Resources.UnloadAsset(ctxAsset);
            int afterUnloadCtxId = (int)ctxIdProp.GetValue(null);
            Row("sel.ctx.unloadAsset", "sameId=" + (afterUnloadCtxId == ctxAssetId)
                + "|loaded=" + AssetDatabase.IsMainAssetAtPathLoaded(ctxAssetPath)
                + "|dm=" + (DataMode)dataModeProp.GetValue(null));

            Selection.objects = Array.Empty<Object>();
        }
        finally
        {
            postMetaEvt.GetRemoveMethod(true).Invoke(null, new object[] { postMetaHandler });
            if (a != null) Object.DestroyImmediate(a);
            if (b != null) Object.DestroyImmediate(b);
            if (c != null) Object.DestroyImmediate(c);
            if (ctx != null) Object.DestroyImmediate(ctx);
        }
    }

    static void RecordSelectionDestroyedEvents()
    {
        var sel = typeof(Selection);
        var selDestEvt = sel.GetEvent("selectedObjectWasDestroyed", k_AnyStatic);
        var nonSelDestEvt = sel.GetEvent("nonSelectedObjectWasDestroyed", k_AnyStatic);

        var a = new GameObject("DestA");
        var b = new GameObject("DestB");
        var c = new GameObject("DestC");
        int aId = a.GetInstanceID(), bId = b.GetInstanceID(), cId = c.GetInstanceID();
        var log = new List<string>();
        string Name(int id) => id == aId ? "A" : id == bId ? "B" : id == cId ? "C" : "other";
        Action<int> onSel = id => log.Add("sel:" + Name(id));
        Action<int> onNonSel = id => log.Add("non:" + Name(id));

        selDestEvt.GetAddMethod(true).Invoke(null, new object[] { onSel });
        nonSelDestEvt.GetAddMethod(true).Invoke(null, new object[] { onNonSel });
        try
        {
            Selection.objects = new Object[] { a };
            log.Clear();
            Object.DestroyImmediate(b);
            Row("sel.destroyEvt.nonSelected", string.Join(",", log));

            log.Clear();
            Object.DestroyImmediate(a);
            Row("sel.destroyEvt.selected", string.Join(",", log));

            // Destroy context-only object
            var ctx = new GameObject("DestCtx");
            int ctxId = ctx.GetInstanceID();
            int ctxTId = ctx.transform.GetInstanceID();
            string NameWithCtx(int id) => id == ctxId ? "Ctx" : id == ctxTId ? "CtxT" : Name(id);
            Action<int> onSel2 = id => log.Add("sel:" + NameWithCtx(id));
            Action<int> onNonSel2 = id => log.Add("non:" + NameWithCtx(id));
            selDestEvt.GetRemoveMethod(true).Invoke(null, new object[] { onSel });
            nonSelDestEvt.GetRemoveMethod(true).Invoke(null, new object[] { onNonSel });
            selDestEvt.GetAddMethod(true).Invoke(null, new object[] { onSel2 });
            nonSelDestEvt.GetAddMethod(true).Invoke(null, new object[] { onNonSel2 });
            try
            {
                Selection.SetActiveObjectWithContext(c, ctx);
                log.Clear();
                Object.DestroyImmediate(ctx);
                Row("sel.destroyEvt.contextOnly", string.Join(",", log));

                // Unload selected vs non-selected asset
                var ua1 = ScriptableObject.CreateInstance<SelProbeAsset>();
                var ua2 = ScriptableObject.CreateInstance<SelProbeAsset>();
                AssetDatabase.CreateAsset(ua1, "Assets/SelUnload1.asset");
                AssetDatabase.CreateAsset(ua2, "Assets/SelUnload2.asset");
                AssetDatabase.SaveAssets();
                Selection.objects = new Object[] { ua1 };
                log.Clear();
                Resources.UnloadAsset(ua2);
                int cNon = log.Count;
                log.Clear();
                Resources.UnloadAsset(ua1);
                int cSel = log.Count;
                Row("sel.destroyEvt.unloadAsset", cNon + "|" + cSel);
            }
            finally
            {
                selDestEvt.GetRemoveMethod(true).Invoke(null, new object[] { onSel2 });
                nonSelDestEvt.GetRemoveMethod(true).Invoke(null, new object[] { onNonSel2 });
                selDestEvt.GetAddMethod(true).Invoke(null, new object[] { onSel });
                nonSelDestEvt.GetAddMethod(true).Invoke(null, new object[] { onNonSel });
            }
        }
        finally
        {
            selDestEvt.GetRemoveMethod(true).Invoke(null, new object[] { onSel });
            nonSelDestEvt.GetRemoveMethod(true).Invoke(null, new object[] { onNonSel });
            Selection.objects = Array.Empty<Object>();
            if (a != null) Object.DestroyImmediate(a);
            if (b != null) Object.DestroyImmediate(b);
            if (c != null) Object.DestroyImmediate(c);
        }
    }

    static void RecordSelectionModesAndDeepGuids()
    {
        var sel = typeof(Selection);
        var getObjectsMode = sel.GetMethod("GetObjectsMode", k_AnyStatic);
        var deepGuidsProp = sel.GetProperty("assetGUIDsDeepSelection", k_AnyStatic);

        AssetDatabase.CreateFolder("Assets", "SelRoot");
        AssetDatabase.CreateFolder("Assets/SelRoot", "Sub");
        var alpha = ScriptableObject.CreateInstance<SelProbeAsset>();
        AssetDatabase.CreateAsset(alpha, "Assets/SelRoot/Alpha.asset");
        var beta = ScriptableObject.CreateInstance<SelProbeAsset>();
        AssetDatabase.CreateAsset(beta, "Assets/SelRoot/Sub/Beta.asset");
        var solo = ScriptableObject.CreateInstance<SelProbeAsset>();
        AssetDatabase.CreateAsset(solo, "Assets/Solo.asset");

        var prefabSrc = new GameObject("SelPrefab");
        var prefabChild = new GameObject("SelPrefabChild");
        prefabChild.transform.SetParent(prefabSrc.transform);
        var prefabAsset = PrefabUtility.SaveAsPrefabAsset(prefabSrc, "Assets/SelRoot/SelPrefab.prefab");
        Object.DestroyImmediate(prefabSrc);
        AssetDatabase.SaveAssets();

        var rootFolder = AssetDatabase.LoadAssetAtPath<Object>("Assets/SelRoot");
        var subFolder = AssetDatabase.LoadAssetAtPath<Object>("Assets/SelRoot/Sub");

        var parent = new GameObject("Parent");
        var child = new GameObject("Child");
        child.transform.SetParent(parent.transform);
        var locked = new GameObject("Locked");
        locked.hideFlags = HideFlags.NotEditable;
        var prefabInst = (GameObject)PrefabUtility.InstantiatePrefab(prefabAsset);
        prefabInst.name = "PrefabInst";

        string rootGuid = AssetDatabase.AssetPathToGUID("Assets/SelRoot");
        string subGuid = AssetDatabase.AssetPathToGUID("Assets/SelRoot/Sub");
        string alphaGuid = AssetDatabase.AssetPathToGUID("Assets/SelRoot/Alpha.asset");
        string betaGuid = AssetDatabase.AssetPathToGUID("Assets/SelRoot/Sub/Beta.asset");
        string soloGuid = AssetDatabase.AssetPathToGUID("Assets/Solo.asset");
        string prefabGuid = AssetDatabase.AssetPathToGUID("Assets/SelRoot/SelPrefab.prefab");

        string MapGuid(string g) => g == rootGuid ? "SelRoot" : g == subGuid ? "Sub"
            : g == alphaGuid ? "Alpha" : g == betaGuid ? "Beta"
            : g == soloGuid ? "Solo" : g == prefabGuid ? "SelPrefab" : g;

        string ObjTag(Object o)
        {
            if (o == null) return "null";
            if (ReferenceEquals(o, rootFolder)) return "Dir:SelRoot";
            if (ReferenceEquals(o, subFolder)) return "Dir:Sub";
            if (ReferenceEquals(o, alpha)) return "Asset:Alpha";
            if (ReferenceEquals(o, beta)) return "Asset:Beta";
            if (ReferenceEquals(o, solo)) return "Asset:Solo";
            if (ReferenceEquals(o, prefabAsset)) return "PrefabAsset";
            if (ReferenceEquals(o, parent)) return "GO:Parent";
            if (ReferenceEquals(o, child)) return "GO:Child";
            if (ReferenceEquals(o, locked)) return "GO:Locked";
            if (ReferenceEquals(o, prefabInst)) return "GO:PrefabInst";
            if (o is GameObject g) return "GO:" + g.name;
            return o.GetType().Name + ":" + o.name;
        }

        string FormatMode(SelectionMode mode)
        {
            var objs = (Object[])getObjectsMode.Invoke(null, new object[] { mode });
            return string.Join(",", objs.Select(ObjTag).OrderBy(s => s, StringComparer.Ordinal));
        }

        try
        {
            // Mixed scene + assets selection
            Selection.objects = new Object[] { parent, child, locked, prefabInst, prefabAsset, solo, rootFolder };
            foreach (var mode in new[]
            {
                SelectionMode.Unfiltered,
                SelectionMode.TopLevel,
                SelectionMode.Deep,
                SelectionMode.ExcludePrefab,
                SelectionMode.Editable,
                SelectionMode.Assets,
                SelectionMode.DeepAssets,
                SelectionMode.TopLevel | SelectionMode.ExcludePrefab,
                SelectionMode.Assets | SelectionMode.Editable,
                SelectionMode.DeepAssets | SelectionMode.ExcludePrefab,
                SelectionMode.DeepAssets | SelectionMode.Editable,
            })
            {
                Row("sel.mode." + mode.ToString().Replace(", ", "_"), FormatMode(mode));
            }

            // GetFiltered<SelProbeAsset> with Assets vs DeepAssets vs Unfiltered
            Row("sel.filtered.unfiltered", string.Join(",", Selection.GetFiltered<SelProbeAsset>(SelectionMode.Unfiltered).Select(ObjTag).OrderBy(s => s, StringComparer.Ordinal)));
            Row("sel.filtered.assets", string.Join(",", Selection.GetFiltered<SelProbeAsset>(SelectionMode.Assets).Select(ObjTag).OrderBy(s => s, StringComparer.Ordinal)));
            Row("sel.filtered.deepAssets", string.Join(",", Selection.GetFiltered<SelProbeAsset>(SelectionMode.DeepAssets).Select(ObjTag).OrderBy(s => s, StringComparer.Ordinal)));

            // assetGUIDsDeepSelection
            Selection.objects = new Object[] { parent };
            Row("sel.deepGuids.sceneOnly", string.Join(",", ((string[])deepGuidsProp.GetValue(null)).Select(MapGuid).OrderBy(s => s, StringComparer.Ordinal)));

            Selection.objects = new Object[] { solo };
            Row("sel.deepGuids.singleAsset", string.Join(",", ((string[])deepGuidsProp.GetValue(null)).Select(MapGuid).OrderBy(s => s, StringComparer.Ordinal)));

            Selection.objects = new Object[] { rootFolder };
            Row("sel.deepGuids.folder", string.Join(",", ((string[])deepGuidsProp.GetValue(null)).Select(MapGuid).OrderBy(s => s, StringComparer.Ordinal)));

            Selection.objects = new Object[] { rootFolder, solo, parent };
            Row("sel.deepGuids.mixed", string.Join(",", ((string[])deepGuidsProp.GetValue(null)).Select(MapGuid).OrderBy(s => s, StringComparer.Ordinal)));
        }
        finally
        {
            Selection.objects = Array.Empty<Object>();
            if (parent != null) Object.DestroyImmediate(parent);
            if (locked != null) Object.DestroyImmediate(locked);
            if (prefabInst != null) Object.DestroyImmediate(prefabInst);
        }
    }

    static void RecordEditorAppCallbacks()
    {
        var ea = typeof(EditorApplication);

        // projectWasLoaded + Internal_ProjectWasLoaded
        var projLoadedFld = ea.GetField("projectWasLoaded", k_AnyStatic);
        var projLoadedCall = ea.GetMethod("Internal_ProjectWasLoaded", k_AnyStatic);
        int projLoadedHits = 0;
        UnityAction projLoadedCb = () => projLoadedHits++;
        projLoadedFld.SetValue(null, Delegate.Combine((Delegate)projLoadedFld.GetValue(null), projLoadedCb));
        try
        {
            projLoadedCall.Invoke(null, null);
            Row("ea.projectWasLoaded", projLoadedHits);
        }
        finally
        {
            projLoadedFld.SetValue(null, Delegate.Remove((Delegate)projLoadedFld.GetValue(null), projLoadedCb));
        }

        // editorApplicationQuit field exists and is UnityAction
        var quitFld = ea.GetField("editorApplicationQuit", k_AnyStatic);
        Row("ea.editorApplicationQuit.type", quitFld != null ? quitFld.FieldType.FullName : "<missing>");

        // globalEventHandler, shortcutHelperBarEventHandler, doPressedKeysTriggerAnyShortcut, windowsReordered
        Row("ea.globalEventHandler.type", ea.GetField("globalEventHandler", k_AnyStatic)?.FieldType.Name ?? "<missing>");
        Row("ea.shortcutHelperBar.type", ea.GetField("shortcutHelperBarEventHandler", k_AnyStatic)?.FieldType.Name ?? "<missing>");

        var shortcutFld = ea.GetField("doPressedKeysTriggerAnyShortcut", k_AnyStatic);
        var shortcutCall = ea.GetMethod("DoPressedKeysTriggerAnyShortcutHandler", k_AnyStatic);
        var origShortcut = (Func<bool>)shortcutFld.GetValue(null);
        try
        {
            shortcutFld.SetValue(null, null);
            bool whenNull = (bool)shortcutCall.Invoke(null, null);
            shortcutFld.SetValue(null, (Func<bool>)(() => true));
            bool whenTrue = (bool)shortcutCall.Invoke(null, null);
            shortcutFld.SetValue(null, (Func<bool>)(() => false));
            bool whenFalse = (bool)shortcutCall.Invoke(null, null);
            Row("ea.doPressedKeysShortcut", whenNull + "|" + whenTrue + "|" + whenFalse);
        }
        finally
        {
            shortcutFld.SetValue(null, origShortcut);
        }

        // windowsReordered + Internal_CallWindowsReordered
        var winReordFld = ea.GetField("windowsReordered", k_AnyStatic);
        var winReordCall = ea.GetMethod("Internal_CallWindowsReordered", k_AnyStatic);
        int winReordHits = 0;
        EditorApplication.CallbackFunction winReordCb = () => winReordHits++;
        winReordFld.SetValue(null, Delegate.Combine((Delegate)winReordFld.GetValue(null), winReordCb));
        try
        {
            winReordCall.Invoke(null, null);
            Row("ea.windowsReordered", winReordHits);
        }
        finally
        {
            winReordFld.SetValue(null, Delegate.Remove((Delegate)winReordFld.GetValue(null), winReordCb));
        }

        // refreshHierarchy + RepaintHierarchyWindow, dirtyHierarchySorting + DirtyHierarchyWindowSorting
        var refHierFld = ea.GetField("refreshHierarchy", k_AnyStatic);
        var dirtySortFld = ea.GetField("dirtyHierarchySorting", k_AnyStatic);
        int refHierHits = 0, dirtySortHits = 0;
        EditorApplication.CallbackFunction refHierCb = () => refHierHits++;
        EditorApplication.CallbackFunction dirtySortCb = () => dirtySortHits++;
        refHierFld.SetValue(null, Delegate.Combine((Delegate)refHierFld.GetValue(null), refHierCb));
        dirtySortFld.SetValue(null, Delegate.Combine((Delegate)dirtySortFld.GetValue(null), dirtySortCb));
        try
        {
            EditorApplication.RepaintHierarchyWindow();
            EditorApplication.DirtyHierarchyWindowSorting();
            Row("ea.hierarchyRepaintSort", refHierHits + "|" + dirtySortHits);
        }
        finally
        {
            refHierFld.SetValue(null, Delegate.Remove((Delegate)refHierFld.GetValue(null), refHierCb));
            dirtySortFld.SetValue(null, Delegate.Remove((Delegate)dirtySortFld.GetValue(null), dirtySortCb));
        }

        // Internal_CallSearchHasChanged, Internal_CallAssetLabelsHaveChanged, Internal_CallAssetBundleNameChanged, Internal_FileMenuSaved
        var searchCall = ea.GetMethod("Internal_CallSearchHasChanged", k_AnyStatic);
        var labelsFld = ea.GetField("assetLabelsChanged", k_AnyStatic);
        var labelsCall = ea.GetMethod("Internal_CallAssetLabelsHaveChanged", k_AnyStatic);
        var bundleFld = ea.GetField("assetBundleNameChanged", k_AnyStatic);
        var bundleCall = ea.GetMethod("Internal_CallAssetBundleNameChanged", k_AnyStatic);
        var savedFld = ea.GetField("fileMenuSaved", k_AnyStatic);
        var savedCall = ea.GetMethod("Internal_FileMenuSaved", k_AnyStatic);
        int searchHits = 0, labelHits = 0, bundleHits = 0, savedHits = 0;
        EditorApplication.CallbackFunction searchCb = () => searchHits++;
        EditorApplication.CallbackFunction labelCb = () => labelHits++;
        EditorApplication.CallbackFunction bundleCb = () => bundleHits++;
        EditorApplication.CallbackFunction savedCb = () => savedHits++;
        EditorApplication.searchChanged += searchCb;
        labelsFld.SetValue(null, Delegate.Combine((Delegate)labelsFld.GetValue(null), labelCb));
        bundleFld.SetValue(null, Delegate.Combine((Delegate)bundleFld.GetValue(null), bundleCb));
        savedFld.SetValue(null, Delegate.Combine((Delegate)savedFld.GetValue(null), savedCb));
        try
        {
            searchCall.Invoke(null, null);
            labelsCall.Invoke(null, null);
            bundleCall.Invoke(null, null);
            savedCall.Invoke(null, null);
            Row("ea.internalChanged", searchHits + "|" + labelHits + "|" + bundleHits + "|" + savedHits);
        }
        finally
        {
            EditorApplication.searchChanged -= searchCb;
            labelsFld.SetValue(null, Delegate.Remove((Delegate)labelsFld.GetValue(null), labelCb));
            bundleFld.SetValue(null, Delegate.Remove((Delegate)bundleFld.GetValue(null), bundleCb));
            savedFld.SetValue(null, Delegate.Remove((Delegate)savedFld.GetValue(null), savedCb));
        }

        // hierarchyWindowChanged vs hierarchyChanged order; projectWindowChanged vs projectChanged order
        var hierOrder = new List<string>();
        var projOrder = new List<string>();
#pragma warning disable 618
        EditorApplication.CallbackFunction hierLegacy = () => hierOrder.Add("legacy");
        Action hierModern = () => hierOrder.Add("modern");
        EditorApplication.CallbackFunction projLegacy = () => projOrder.Add("legacy");
        Action projModern = () => projOrder.Add("modern");
        EditorApplication.hierarchyWindowChanged += hierLegacy;
        EditorApplication.hierarchyChanged += hierModern;
        EditorApplication.projectWindowChanged += projLegacy;
        EditorApplication.projectChanged += projModern;
        try
        {
            ea.GetMethod("Internal_CallHierarchyHasChanged", k_AnyStatic).Invoke(null, null);
            ea.GetMethod("Internal_CallProjectHasChanged", k_AnyStatic).Invoke(null, null);
            Row("ea.hierarchyOrder", string.Join(",", hierOrder));
            Row("ea.projectOrder", string.Join(",", projOrder));
        }
        finally
        {
            EditorApplication.hierarchyWindowChanged -= hierLegacy;
            EditorApplication.hierarchyChanged -= hierModern;
            EditorApplication.projectWindowChanged -= projLegacy;
            EditorApplication.projectChanged -= projModern;
        }

        // playmodeStateChanged vs pauseStateChanged order on isPaused toggle
        var pauseOrder = new List<string>();
        EditorApplication.CallbackFunction pmLegacy = () => pauseOrder.Add("legacy:" + EditorApplication.isPaused);
        Action<PauseState> pmModern = s => pauseOrder.Add("pause:" + s);
        EditorApplication.playmodeStateChanged += pmLegacy;
        EditorApplication.pauseStateChanged += pmModern;
        bool origPaused = EditorApplication.isPaused;
        try
        {
            EditorApplication.isPaused = !origPaused;
            EditorApplication.isPaused = origPaused;
            Row("ea.pauseLegacyOrder", string.Join(",", pauseOrder));
        }
        finally
        {
            EditorApplication.playmodeStateChanged -= pmLegacy;
            EditorApplication.pauseStateChanged -= pmModern;
            EditorApplication.isPaused = origPaused;
        }
#pragma warning restore 618

        // contextualPropertyMenu interaction with EditorGUIUtility.ContextualPropertyMenuCallback
        int eaCtxHits = 0, eguCtxHits = 0;
        EditorApplication.SerializedPropertyCallbackFunction eaCtxCb = (m, p) => eaCtxHits++;
        Action<GenericMenu, SerializedProperty> eguCtxCb = (m, p) => eguCtxHits++;
        var eguCtxEvt = typeof(EditorGUIUtility).GetEvent("contextualPropertyMenu", k_AnyStatic);
        var eguCtxCall = typeof(EditorGUIUtility).GetMethod("ContextualPropertyMenuCallback", k_AnyStatic);
        EditorApplication.contextualPropertyMenu += eaCtxCb;
        eguCtxEvt.GetAddMethod(true).Invoke(null, new object[] { eguCtxCb });
        try
        {
            eguCtxCall.Invoke(null, new object[] { new GenericMenu(), null });
            Row("ea.contextualPropertyMenu", eaCtxHits + "|" + eguCtxHits);
        }
        finally
        {
            EditorApplication.contextualPropertyMenu -= eaCtxCb;
            eguCtxEvt.GetRemoveMethod(true).Invoke(null, new object[] { eguCtxCb });
        }

        // Internal_CallDelayFunctions (drain + re-entrant registration)
        var callDelay = ea.GetMethod("Internal_CallDelayFunctions", k_AnyStatic);
        var delayLog = new List<string>();
        EditorApplication.delayCall += () =>
        {
            delayLog.Add("first");
            EditorApplication.delayCall += () => delayLog.Add("reentrant");
        };
        callDelay.Invoke(null, null);
        string after1 = string.Join(",", delayLog);
        callDelay.Invoke(null, null);
        string after2 = string.Join(",", delayLog);
        Row("ea.callDelayFunctions", after1 + "|" + after2);

        // Internal_CallUpdateFunctions + Internal_InvokeTickEvents
        var callUpdate = ea.GetMethod("Internal_CallUpdateFunctions", k_AnyStatic);
        var invokeTick = ea.GetMethod("Internal_InvokeTickEvents", k_AnyStatic);
        int updHits = 0, tickHits = 0;
        EditorApplication.CallbackFunction updCb = () => updHits++;
        EditorApplication.CallbackFunction tickCb = () => tickHits++;
        var tickEvt = ea.GetEvent("tick", k_AnyStatic);
        EditorApplication.update += updCb;
        tickEvt.GetAddMethod(true).Invoke(null, new object[] { tickCb });
        try
        {
            callUpdate.Invoke(null, null);
            invokeTick.Invoke(null, null);
            Row("ea.callUpdateTick", updHits + "|" + tickHits);
        }
        finally
        {
            EditorApplication.update -= updCb;
            tickEvt.GetRemoveMethod(true).Invoke(null, new object[] { tickCb });
        }

        // Internal_SwitchSkin
        var skinProp = typeof(EditorGUIUtility).GetProperty("skinIndex", k_AnyStatic);
        var eaSwitchSkin = ea.GetMethod("Internal_SwitchSkin", k_AnyStatic);
        int origSkin = (int)skinProp.GetValue(null);
        bool origHadPref = EditorPrefs.HasKey("UserSkin");
        int origPrefVal = EditorPrefs.GetInt("UserSkin", -999);
        try
        {
            skinProp.SetValue(null, 0);
            eaSwitchSkin.Invoke(null, null);
            int s1 = (int)skinProp.GetValue(null);
            eaSwitchSkin.Invoke(null, null);
            int s2 = (int)skinProp.GetValue(null);
            Row("ea.switchSkin", s1 + "|" + s2);
        }
        finally
        {
            skinProp.SetValue(null, origSkin);
            if (!origHadPref) EditorPrefs.DeleteKey("UserSkin");
            else if (origPrefVal != origSkin) EditorPrefs.SetInt("UserSkin", origPrefVal);
        }
    }

    static void RecordEditorAppQueriesAndMenu()
    {
        var ea = typeof(EditorApplication);

        // SetSceneRepaintDirty + RequestRepaintAllViews
        ea.GetMethod("SetSceneRepaintDirty", k_AnyStatic).Invoke(null, null);
        ea.GetMethod("RequestRepaintAllViews", k_AnyStatic).Invoke(null, null);
        Row("ea.repaintHelpers", "ok");

#pragma warning disable 618
        Row("ea.scriptingRuntimeVersion", EditorApplication.scriptingRuntimeVersion.ToString());
#pragma warning restore 618
        Row("ea.isInitialized", ea.GetMethod("IsInitialized", k_AnyStatic).Invoke(null, null));

        // CanReloadAssemblies
        var canReload = ea.GetMethod("CanReloadAssemblies", k_AnyStatic);
        bool c0 = (bool)canReload.Invoke(null, null);
        EditorApplication.LockReloadAssemblies();
        bool c1 = (bool)canReload.Invoke(null, null);
        EditorApplication.LockReloadAssemblies();
        EditorApplication.UnlockReloadAssemblies();
        bool c2 = (bool)canReload.Invoke(null, null);
        EditorApplication.UnlockReloadAssemblies();
        bool c3 = (bool)canReload.Invoke(null, null);
        EditorApplication.UnlockReloadAssemblies(); // extra unlock
        bool c4 = (bool)canReload.Invoke(null, null);
        Row("ea.canReload", $"{c0}|{c1}|{c2}|{c3}|{c4}");

        // ValidateMenuItem
        var validateMenu = ea.GetMethod("ValidateMenuItem", k_AnyStatic);
        Row("ea.validateMenu.enabled", Catch(() => validateMenu.Invoke(null, new object[] { "ProbeMenu/EnabledItem" })));
        Row("ea.validateMenu.disabled", Catch(() => validateMenu.Invoke(null, new object[] { "ProbeMenu/DisabledItem" })));
        Row("ea.validateMenu.plain", Catch(() => validateMenu.Invoke(null, new object[] { "ProbeMenu/PlainItem" })));
        Row("ea.validateMenu.hotkeyStripped", Catch(() => validateMenu.Invoke(null, new object[] { "ProbeMenu/HotkeyItem" })));
        Row("ea.validateMenu.missing", Catch(() => validateMenu.Invoke(null, new object[] { "ProbeMenu/NoSuchItem" })));
        Row("ea.validateMenu.empty", Catch(() => validateMenu.Invoke(null, new object[] { "" })));
        Row("ea.validateMenu.null", Catch(() => validateMenu.Invoke(null, new object[] { null })));

        // kLastOpenedScene, isBuildingAnyResources, isPackageManagerDisabled
        Row("ea.kLastOpenedScene", ea.GetProperty("kLastOpenedScene", k_AnyStatic).GetValue(null));
        Row("ea.isBuildingAnyResources", ea.GetProperty("isBuildingAnyResources", k_AnyStatic).GetValue(null));
        Row("ea.isPackageManagerDisabled", ea.GetProperty("isPackageManagerDisabled", k_AnyStatic).GetValue(null));

        // tagManager + renderSettings
        var tm1 = (Object)ea.GetProperty("tagManager", k_AnyStatic).GetValue(null);
        var tm2 = (Object)ea.GetProperty("tagManager", k_AnyStatic).GetValue(null);
        Row("ea.tagManager", (tm1 != null) + "|" + (tm1 != null ? tm1.GetType().FullName : "<null>") + "|" + ReferenceEquals(tm1, tm2));

        var rs1 = (Object)ea.GetProperty("renderSettings", k_AnyStatic).GetValue(null);
        var getRs = typeof(RenderSettings).GetMethod("GetRenderSettings", k_AnyStatic);
        var rs2 = (Object)getRs.Invoke(null, null);
        Row("ea.renderSettings", (rs1 != null) + "|" + (rs1 != null ? rs1.GetType().FullName : "<null>") + "|" + ReferenceEquals(rs1, rs2));

        // buildSessionGUID
        var g1 = (GUID)ea.GetProperty("buildSessionGUID", k_AnyStatic).GetValue(null);
        var g2 = (GUID)ea.GetProperty("buildSessionGUID", k_AnyStatic).GetValue(null);
        Row("ea.buildSessionGUID", (!g1.Empty()) + "|" + (g1 == g2));

        // GetDefaultProjectName
        Row("ea.defaultProjectName", ea.GetMethod("GetDefaultProjectName", k_AnyStatic).Invoke(null, null));
    }

    static void RecordEditorAppSceneWrappers()
    {
        var ea = typeof(EditorApplication);

#pragma warning disable 618
        Row("ea.scene.isDirty", EditorApplication.isSceneDirty);
        Row("ea.scene.saveForce", ea.GetMethod("SaveCurrentSceneIfUserWantsToForce", k_AnyStatic).Invoke(null, null));
        Row("ea.scene.saveIfWantsInPlay", Catch(() => EditorApplication.SaveCurrentSceneIfUserWantsTo()));
        Row("ea.scene.markDirtyInPlay", Catch(() => { EditorApplication.MarkSceneDirty(); return "ok"; }));
        Row("ea.scene.openInPlay", Catch(() => EditorApplication.OpenScene("Assets/Scenes/Probe.unity")));
        Row("ea.scene.saveInPlay", Catch(() => EditorApplication.SaveScene()));
        Row("ea.scene.savePathInPlay", Catch(() => EditorApplication.SaveScene("Assets/Scenes/Probe.unity")));
        Row("ea.scene.saveCopyInPlay", Catch(() => EditorApplication.SaveScene("Assets/Scenes/Probe.unity", true)));

        // SaveAssets (obsolete error=true -> call via reflection)
        var saveAssets = ea.GetMethod("SaveAssets", k_AnyStatic);
        Row("ea.scene.saveAssets", Catch(() => { saveAssets.Invoke(null, null); return "ok"; }));

        // LoadLevelAdditiveInPlayMode + LoadLevelAdditiveAsyncInPlayMode
        int countBefore = SceneManager.sceneCount;
        EditorApplication.LoadLevelAdditiveInPlayMode("Assets/Scenes/Probe.unity");
        int countAfterAdd = SceneManager.sceneCount;
        var asyncOp = EditorApplication.LoadLevelAdditiveAsyncInPlayMode("Assets/Scenes/Probe.unity");
        Row("ea.scene.loadAdditive", (countAfterAdd - countBefore) + "|" + (asyncOp != null));
#pragma warning restore 618
    }

    static void RecordDeferredSelectionChecks(string output)
    {
        var sel = typeof(Selection);
        var setFullObj = sel.GetMethod("SetFullSelection", k_AnyStatic);
        var updateMeta = sel.GetMethod("UpdateSelectionMetaData", k_AnyStatic);
        var ctxIdProp = sel.GetProperty("activeContextInstanceID", k_AnyStatic);
        var postMetaEvt = sel.GetEvent("postProcessSelectionMetadata", k_AnyStatic);
        var postMetaCall = sel.GetMethod("Internal_PostProcessSelectionMetadata", k_AnyStatic);

        var a = new GameObject("DefA");
        var ctx = new GameObject("DefCtx");
        int ctxId = ctx.GetInstanceID();
        int postHits = 0;
        int selChangedHits = 0;
        Action postCb = () => postHits++;
        Action selCb = () => selChangedHits++;
        postMetaEvt.GetAddMethod(true).Invoke(null, new object[] { postCb });
        Selection.selectionChanged += selCb;

        int step = 0;
        void Tick()
        {
            step++;
            if (step == 1)
            {
                setFullObj.Invoke(null, new object[] { new Object[] { a }, a, ctx, DataMode.Runtime });
                postHits = 0;
                selChangedHits = 0;
            }
            else if (step == 4)
            {
                Row("sel.deferred.afterFull", postHits + "|" + selChangedHits);
                postHits = 0;
                selChangedHits = 0;
                updateMeta.Invoke(null, new object[] { ctx, DataMode.Authoring });
            }
            else if (step == 7)
            {
                Row("sel.deferred.afterUpdateMeta", postHits + "|" + selChangedHits);
                postHits = 0;
                postMetaCall.Invoke(null, null);
                Row("sel.postMeta.directInvoke", postHits);
                Object.DestroyImmediate(ctx);
            }
            else if (step == 10)
            {
                int afterId = (int)ctxIdProp.GetValue(null);
                Row("sel.deferred.ctxIdAfterDestroy", (afterId == ctxId) + "|" + (afterId == 0));
                EditorApplication.update -= Tick;
                postMetaEvt.GetRemoveMethod(true).Invoke(null, new object[] { postCb });
                Selection.selectionChanged -= selCb;
                Selection.objects = Array.Empty<Object>();
                if (a != null) Object.DestroyImmediate(a);
                Finish(output);
            }
        }
        EditorApplication.update += Tick;
    }

    static string Catch(Func<object> fn)
    {
        try { var v = fn(); return "ok:" + (v == null ? "<null>" : v.ToString()); }
        catch (TargetInvocationException tie) { return "ex:" + (tie.InnerException ?? tie).GetType().Name; }
        catch (Exception e) { return "ex:" + e.GetType().Name; }
    }

    static void Row(string key, object value)
    {
        s_Rows.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"")
            .Append(Escape(value?.ToString() ?? "<null>")).Append("\"}\n");
    }

    static string Escape(string s) => s
        .Replace("\\", "\\\\")
        .Replace("\"", "\\\"")
        .Replace("\b", "\\b")
        .Replace("\f", "\\f")
        .Replace("\n", "\\n")
        .Replace("\r", "\\r")
        .Replace("\t", "\\t");
}
