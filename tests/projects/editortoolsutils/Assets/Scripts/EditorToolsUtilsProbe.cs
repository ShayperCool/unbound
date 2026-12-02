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
using UnityEditorInternal;
#endif

public class EditorToolsUtilsProbe : MonoBehaviour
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

    static string F(float v) => v.ToString("0.###", CultureInfo.InvariantCulture);
    static string V2(Vector2 v) => $"{F(v.x)},{F(v.y)}";
    static string V3(Vector3 v) => $"{F(v.x)},{F(v.y)},{F(v.z)}";
    static string Q4(Quaternion q)
    {
        if (q.w < 0f || (q.w == 0f && (q.x < 0f || (q.x == 0f && (q.y < 0f || (q.y == 0f && q.z < 0f))))))
            q = new Quaternion(-q.x, -q.y, -q.z, -q.w);
        return $"{F(q.x)},{F(q.y)},{F(q.z)},{F(q.w)}";
    }
    static string Bnd(Bounds b) => $"{V3(b.center)}|{V3(b.size)}";

    static string CatchTypeAndMessage(Action action)
    {
        try
        {
            action();
            return "ok";
        }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return FormatEx(tie.InnerException);
        }
        catch (Exception ex)
        {
            return FormatEx(ex);
        }
    }

    static string FormatEx(Exception ex)
    {
        string msg = (ex.Message ?? "").Replace("\r\n", "\n");
        if (ex is ArgumentException ae && !string.IsNullOrEmpty(ae.ParamName))
            return ex.GetType().Name + ":" + ae.ParamName + ":" + msg;
        return ex.GetType().Name + ":" + msg;
    }

    static string CaptureLogs(Action action)
    {
        var logs = new List<string>();
        Application.LogCallback cb = (cond, trace, type) =>
        {
            logs.Add(type + ":" + (cond ?? "").Replace("\r\n", "\n"));
        };
        Application.logMessageReceived += cb;
        try { action(); }
        finally { Application.logMessageReceived -= cb; }
        return logs.Count == 0 ? "<none>" : string.Join(" || ", logs);
    }

    static void Run()
    {
        s_Rows.Clear();
#if UNITY_EDITOR
        var editorAsm = typeof(Editor).Assembly;

        try { MeasureAssetsMenuUtility(editorAsm); } catch (Exception ex) { Row("ERR.assetsMenu", FormatEx(ex)); }
        try { MeasureTransformUtils(editorAsm); } catch (Exception ex) { Row("ERR.transformUtils", FormatEx(ex)); }
        try { MeasureTools(editorAsm); } catch (Exception ex) { Row("ERR.tools", FormatEx(ex)); }
        try { MeasureEditor(editorAsm); } catch (Exception ex) { Row("ERR.editor", FormatEx(ex)); }
        try { MeasureEditorGUIUtility(editorAsm); } catch (Exception ex) { Row("ERR.editorGuiUtil", FormatEx(ex)); }
        try { MeasureInternalEditorUtility(editorAsm); } catch (Exception ex) { Row("ERR.internalUtil", FormatEx(ex)); }
        try { MeasureEditorUtility(editorAsm); } catch (Exception ex) { Row("ERR.editorUtil", FormatEx(ex)); }
#endif

        string outDir = Environment.GetEnvironmentVariable("EDITORTOOLSUTILS_PROBE_OUT");
        if (!string.IsNullOrEmpty(outDir))
        {
            s_Rows.Add("{\"k\":\"complete\",\"v\":true}");
            Directory.CreateDirectory(outDir);
            File.WriteAllText(Path.Combine(outDir, "values.jsonl"), string.Join("\n", s_Rows) + "\n", new UTF8Encoding(false));
        }
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#endif
    }

#if UNITY_EDITOR
    static void MeasureAssetsMenuUtility(Assembly editorAsm)
    {
        var utilType = editorAsm.GetType("UnityEditor.AssetsMenuUtility", true);
        var enumType = editorAsm.GetType("UnityEditor.ScriptTemplate", true);
        var getPath = utilType.GetMethod("GetScriptTemplatePath", BindingFlags.Public | BindingFlags.Static, null, new[] { enumType }, null);
        var selImm = utilType.GetMethod("SelectionHasImmutable", BindingFlags.Public | BindingFlags.Static);

        string contents = EditorApplication.applicationContentsPath.Replace('\\', '/').TrimEnd('/');
        foreach (var val in Enum.GetValues(enumType))
        {
            string name = Enum.GetName(enumType, val);
            int idx = (int)val;
            if (name == "Count") continue;
            string p = (string)getPath.Invoke(null, new[] { val });
            string norm = p == null ? "<null>" : p.Replace('\\', '/');
            bool startsWithContents = norm.StartsWith(contents + "/", StringComparison.Ordinal);
            string rel = startsWithContents ? "<CONTENTS>/" + norm.Substring(contents.Length + 1) : norm;
            bool exists = !string.IsNullOrEmpty(p) && File.Exists(p);
            Row("assetsMenu.tpl." + idx + "." + name, rel + "|exists=" + exists);
        }

        // Out-of-range ScriptTemplate indices read out-of-bounds native memory in Unity; omitted.

        // SelectionHasImmutable
        var savedSel = Selection.objects;
        var go = new GameObject("MutableGO");
        try
        {
            Selection.objects = Array.Empty<UnityEngine.Object>();
            Row("assetsMenu.imm.empty", selImm.Invoke(null, null));

            Selection.objects = new UnityEngine.Object[] { go };
            Row("assetsMenu.imm.sceneGo", selImm.Invoke(null, null));

            var scriptAsset = AssetDatabase.LoadAssetAtPath<MonoScript>("Assets/Scripts/EditorToolsUtilsProbe.cs");
            Selection.objects = scriptAsset != null ? new UnityEngine.Object[] { scriptAsset } : Array.Empty<UnityEngine.Object>();
            Row("assetsMenu.imm.scriptAsset", (scriptAsset != null) + "|" + selImm.Invoke(null, null));

            var pkgAsset = AssetDatabase.LoadAssetAtPath<TextAsset>("Packages/com.unity.modules.imgui/package.json");
            if (pkgAsset != null)
            {
                Selection.objects = new UnityEngine.Object[] { pkgAsset };
                Row("assetsMenu.imm.pkgAsset", selImm.Invoke(null, null));
                Selection.objects = new UnityEngine.Object[] { scriptAsset, pkgAsset };
                Row("assetsMenu.imm.mixed", selImm.Invoke(null, null));
            }
            else
            {
                Row("assetsMenu.imm.pkgAsset", "<missing>");
            }
        }
        finally
        {
            Selection.objects = savedSel;
            UnityEngine.Object.DestroyImmediate(go);
        }
    }

    static void MeasureTransformUtils(Assembly editorAsm)
    {
        var go1 = new GameObject("TU_1");
        var go2 = new GameObject("TU_2");
        try
        {
            var t1 = go1.transform;
            var t2 = go2.transform;

            Row("tu.rot.initial", V3(TransformUtils.GetInspectorRotation(t1)));
            TransformUtils.SetInspectorRotation(t1, new Vector3(370f, -45f, 725f));
            Row("tu.rot.afterSet", V3(TransformUtils.GetInspectorRotation(t1)));
            Row("tu.rot.localEuler", V3(t1.localEulerAngles));

            // Rotation order via internal property
            var rotOrderProp = typeof(Transform).GetProperty("rotationOrder", BindingFlags.Instance | BindingFlags.NonPublic);
            var orderType = rotOrderProp.PropertyType;
            rotOrderProp.SetValue(t1, Enum.Parse(orderType, "OrderYXZ"));
            TransformUtils.SetInspectorRotation(t1, new Vector3(30f, 60f, 90f));
            Row("tu.rot.yxz", V3(TransformUtils.GetInspectorRotation(t1)));
            Row("tu.rot.yxzQuat", Q4(t1.localRotation));

            // Null transform
            Row("tu.rot.getNull", CatchTypeAndMessage(() => TransformUtils.GetInspectorRotation(null)));
            Row("tu.rot.setNull", CatchTypeAndMessage(() => TransformUtils.SetInspectorRotation(null, Vector3.zero)));

            // ConstrainProportions single & array
            Row("tu.cp.init1", TransformUtils.GetConstrainProportions(t1));
            Row("tu.cp.initArr", TransformUtils.GetConstrainProportions(new[] { t1, t2 }));
            Row("tu.cp.emptyArr", TransformUtils.GetConstrainProportions(Array.Empty<Transform>()));
            Row("tu.cp.nullArrGet", CatchTypeAndMessage(() => TransformUtils.GetConstrainProportions((Transform[])null)));
            Row("tu.cp.nullElemGet", CatchTypeAndMessage(() => Row("tu.cp.nullElemGet.val", TransformUtils.GetConstrainProportions(new Transform[] { null }))));

            TransformUtils.SetConstrainProportions(t1, true);
            Row("tu.cp.afterTrue1", TransformUtils.GetConstrainProportions(t1) + "|" + TransformUtils.GetConstrainProportions(t2));
            Row("tu.cp.mixedArr", TransformUtils.GetConstrainProportions(new[] { t1, t2 }));

            TransformUtils.SetConstrainProportions(new[] { t1, t2 }, true);
            Row("tu.cp.bothTrueArr", TransformUtils.GetConstrainProportions(new[] { t1, t2 }));

            TransformUtils.SetConstrainProportions(new[] { t1, t2 }, false);
            Row("tu.cp.bothFalseArr", TransformUtils.GetConstrainProportions(t1) + "|" + TransformUtils.GetConstrainProportions(t2));

            Row("tu.cp.nullSingleSet", CatchTypeAndMessage(() => TransformUtils.SetConstrainProportions((Transform)null, true)));
            Row("tu.cp.nullElemSet", CatchTypeAndMessage(() => TransformUtils.SetConstrainProportions(new[] { t1, null }, true)));
            Row("tu.cp.nullArrSet", CatchTypeAndMessage(() => TransformUtils.SetConstrainProportions((Transform[])null, true)));
            Row("tu.cp.emptyArrSet", CatchTypeAndMessage(() => TransformUtils.SetConstrainProportions(Array.Empty<Transform>(), true)));

            // Undo recording via TransformUtils.SetConstrainProportions and direct null call on ConstrainProportionsTransformScale
            TransformUtils.SetConstrainProportions(t1, false);
            Undo.FlushUndoRecordObjects();
            Undo.IncrementCurrentGroup();
            TransformUtils.SetConstrainProportions(t1, true);
            Undo.FlushUndoRecordObjects();
            string undoGroupName = Undo.GetCurrentGroupName();
            bool beforeUndo = TransformUtils.GetConstrainProportions(t1);
            Undo.PerformUndo();
            bool afterUndo = TransformUtils.GetConstrainProportions(t1);
            Row("tu.cp.undo", undoGroupName + "|" + beforeUndo + "|" + afterUndo);
            var cpType = editorAsm.GetType("UnityEditor.ConstrainProportionsTransformScale", true);
            var cpSet = cpType.GetMethod("SetConstrainProportions", BindingFlags.NonPublic | BindingFlags.Static);
            Row("tu.cp.directNull", CatchTypeAndMessage(() => cpSet.Invoke(null, new object[] { null, true })));

            // Selection.DoAllGOsHaveConstrainProportionsEnabled
            var doAll = typeof(Selection).GetMethod("DoAllGOsHaveConstrainProportionsEnabled", BindingFlags.NonPublic | BindingFlags.Static);
            TransformUtils.SetConstrainProportions(t1, true);
            TransformUtils.SetConstrainProportions(t2, true);
            Row("tu.selDoAll.gos", doAll.Invoke(null, new object[] { new UnityEngine.Object[] { go1, go2 } }));
            Row("tu.selDoAll.transforms", doAll.Invoke(null, new object[] { new UnityEngine.Object[] { t1, t2 } }));
            var so = ScriptableObject.CreateInstance<TUHelperSO>();
            Row("tu.selDoAll.nonGo", doAll.Invoke(null, new object[] { new UnityEngine.Object[] { so } }));
            Row("tu.selDoAll.empty", doAll.Invoke(null, new object[] { Array.Empty<UnityEngine.Object>() }));
            UnityEngine.Object.DestroyImmediate(so);
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(go1);
            UnityEngine.Object.DestroyImmediate(go2);
        }
    }

    static void MeasureTools(Assembly editorAsm)
    {
        int origLocked = Tools.lockedLayers;
        int origVisible = Tools.visibleLayers;
        Tool origTool = Tools.current;
        try
        {
            Row("tools.locked.initial", origLocked);
            Tools.lockedLayers = 1 << 5;
            Row("tools.locked.set", Tools.lockedLayers);
            Tools.lockedLayers = -1;
            Row("tools.locked.all", Tools.lockedLayers);
            Tools.lockedLayers = 0;
            Row("tools.locked.zero", Tools.lockedLayers);

            // EditorGUIUtility.SetVisibleLayers / SetLockedLayers
            var setVis = typeof(EditorGUIUtility).GetMethod("SetVisibleLayers", BindingFlags.NonPublic | BindingFlags.Static);
            var setLock = typeof(EditorGUIUtility).GetMethod("SetLockedLayers", BindingFlags.NonPublic | BindingFlags.Static);
            Row("tools.guiSetVis", CaptureLogs(() => setVis.Invoke(null, new object[] { 3 })) + "|vis=" + Tools.visibleLayers);
            Row("tools.guiSetLock", CaptureLogs(() => setLock.Invoke(null, new object[] { 7 })) + "|lock=" + Tools.lockedLayers);

            // Tools.onToolChanged
            var onToolChangedField = typeof(Tools).GetField("onToolChanged", BindingFlags.NonPublic | BindingFlags.Static);
            var delType = onToolChangedField.FieldType;
            var events = new List<string>();
            Action<Tool, Tool> recorder = (from, to) => events.Add(from + "->" + to);
            var del = Delegate.CreateDelegate(delType, recorder.Target, recorder.Method);
            var prevDel = (Delegate)onToolChangedField.GetValue(null);
            onToolChangedField.SetValue(null, Delegate.Combine(prevDel, del));
            try
            {
                Tools.current = Tool.Move;
                Tools.current = Tool.Rotate;
                Tools.current = Tool.Scale;
                Tools.current = Tool.Scale; // same tool
                Tools.current = Tool.Move;
            }
            finally
            {
                onToolChangedField.SetValue(null, prevDel);
            }
            Row("tools.onToolChanged", string.Join(",", events));

            // SyncToolEnum & RepaintAllToolViews
            var syncToolEnum = typeof(Tools).GetMethod("SyncToolEnum", BindingFlags.NonPublic | BindingFlags.Static);
            var repaintAll = typeof(Tools).GetMethod("RepaintAllToolViews", BindingFlags.NonPublic | BindingFlags.Static);
            Row("tools.syncToolEnum", CaptureLogs(() => syncToolEnum.Invoke(null, null)));
            Row("tools.repaintAll", CaptureLogs(() => repaintAll.Invoke(null, null)));

            // handleRect / handleRectRotation / LockHandleRectRotation / UnlockHandleRectRotation without SceneView
            Row("tools.handleRect.noView", CatchTypeAndMessage(() => _ = Tools.handleRect));
            Row("tools.handleRectRot.noView", CatchTypeAndMessage(() => _ = Tools.handleRectRotation));
            var lockRect = typeof(Tools).GetMethod("LockHandleRectRotation", BindingFlags.NonPublic | BindingFlags.Static);
            var unlockRect = typeof(Tools).GetMethod("UnlockHandleRectRotation", BindingFlags.NonPublic | BindingFlags.Static);
            Row("tools.lockRect.noView", CatchTypeAndMessage(() => lockRect.Invoke(null, null)));
            Row("tools.unlockRect", CatchTypeAndMessage(() => unlockRect.Invoke(null, null)));

            // vertexDraggingShortcutEvent
            var vdProp = typeof(Tools).GetProperty("vertexDraggingShortcutEvent", BindingFlags.NonPublic | BindingFlags.Static);
            var evt = (Event)vdProp.GetValue(null);
            Row("tools.vertexDragEvt.init", evt == null ? "<null>" : (evt.type + "|" + evt.keyCode + "|" + evt.modifiers));
            var customEvt = new Event { type = EventType.KeyDown, keyCode = KeyCode.V };
            vdProp.SetValue(null, customEvt);
            var evt2 = (Event)vdProp.GetValue(null);
            Row("tools.vertexDragEvt.set", evt2 == null ? "<null>" : (evt2.type + "|" + evt2.keyCode));
            vdProp.SetValue(null, null);
            var evt3 = (Event)vdProp.GetValue(null);
            Row("tools.vertexDragEvt.afterNull", evt3 == null ? "<null>" : (evt3.type + "|" + evt3.keyCode + "|" + evt3.modifiers));
        }
        finally
        {
            Tools.lockedLayers = origLocked;
            Tools.visibleLayers = origVisible;
            Tools.current = origTool;
        }
    }

    static void MeasureEditor(Assembly editorAsm)
    {
        var kLineHeight = typeof(Editor).GetField("kLineHeight", BindingFlags.NonPublic | BindingFlags.Static);
        Row("ed.kLineHeight", F((float)kLineHeight.GetValue(null)));

        var go1 = new GameObject("EdGO1");
        var go2 = new GameObject("EdGO2");
        var soSingle = ScriptableObject.CreateInstance<TUSingleSO>();
        var soMulti = ScriptableObject.CreateInstance<TUMultiSO>();
        Editor edGo = null, edSingle = null, edMulti = null, edMultiDerived = null, edMultiT = null, edScript = null, edPkg = null;
        try
        {
            edGo = Editor.CreateEditor(go1);
            edSingle = Editor.CreateEditor(soSingle, typeof(TUSingleEditor));
            edMulti = Editor.CreateEditor(soMulti, typeof(TUMultiEditor));
            edMultiDerived = Editor.CreateEditor(soMulti, typeof(TUMultiDerivedEditor));

            var canMultiProp = typeof(Editor).GetProperty("canEditMultipleObjects", BindingFlags.Instance | BindingFlags.NonPublic);
            Row("ed.canMulti.single", canMultiProp.GetValue(edSingle));
            Row("ed.canMulti.multi", canMultiProp.GetValue(edMulti));
            Row("ed.canMulti.derived", canMultiProp.GetValue(edMultiDerived));

            var isEnabled = typeof(Editor).GetMethod("IsEnabled", BindingFlags.Instance | BindingFlags.NonPublic);
            var isOpenForEdit = typeof(Editor).GetMethod("IsOpenForEdit", BindingFlags.Instance | BindingFlags.NonPublic);
            var isAppOpen = typeof(Editor).GetMethod("IsAppropriateFileOpenForEdit", BindingFlags.Static | BindingFlags.NonPublic);
            var hasLarge = typeof(Editor).GetMethod("HasLargeHeader", BindingFlags.Instance | BindingFlags.NonPublic);
            var shouldHideOpen = typeof(Editor).GetMethod("ShouldHideOpenButton", BindingFlags.Instance | BindingFlags.NonPublic);
            var canOpenMulti = typeof(Editor).GetMethod("CanOpenMultipleObjects", BindingFlags.Instance | BindingFlags.NonPublic);
            var shouldMakeEditable = typeof(Editor).GetMethod("ShouldTryToMakeEditableOnOpen", BindingFlags.Instance | BindingFlags.NonPublic);
            var setHidden = typeof(Editor).GetMethod("InternalSetHidden", BindingFlags.Instance | BindingFlags.NonPublic);
            var setCtx = typeof(Editor).GetMethod("InternalSetContextObject", BindingFlags.Instance | BindingFlags.NonPublic);
            var getBounds = typeof(Editor).GetMethod("GetWorldBoundsOfTarget", BindingFlags.Instance | BindingFlags.NonPublic);
            var onForceReload = typeof(Editor).GetMethod("OnForceReloadInspector", BindingFlags.Instance | BindingFlags.NonPublic);
            var dirtyProp = typeof(Editor).GetProperty("isInspectorDirty", BindingFlags.Instance | BindingFlags.NonPublic);
            var viewerProp = typeof(Editor).GetProperty("propertyViewer", BindingFlags.Instance | BindingFlags.NonPublic);
            var hideField = typeof(Editor).GetField("hideInspector", BindingFlags.Instance | BindingFlags.NonPublic);
            var getOpt = typeof(Editor).GetMethod("GetOptimizedGUIBlock", BindingFlags.Instance | BindingFlags.NonPublic);
            var onOpt = typeof(Editor).GetMethod("OnOptimizedInspectorGUI", BindingFlags.Instance | BindingFlags.NonPublic);
            var cleanupProp = typeof(Editor).GetMethod("CleanupPropertyEditor", BindingFlags.Instance | BindingFlags.NonPublic);
            var postIconField = typeof(Editor).GetField("OnPostIconGUI", BindingFlags.Static | BindingFlags.NonPublic);

            Row("ed.isEnabled.sceneGo", isEnabled.Invoke(edGo, null));
            Row("ed.isOpen.sceneGo", isOpenForEdit.Invoke(edGo, null));
            Row("ed.hasLarge.sceneGo", hasLarge.Invoke(edGo, null));
            Row("ed.shouldHideOpen.default", shouldHideOpen.Invoke(edSingle, null));
            Row("ed.canOpenMulti.default", canOpenMulti.Invoke(edSingle, null));
            Row("ed.shouldMakeEditable.default", shouldMakeEditable.Invoke(edSingle, null));

            go1.hideFlags = HideFlags.NotEditable;
            Row("ed.isEnabled.notEditable", isEnabled.Invoke(edGo, null));
            Row("ed.isOpen.notEditable", isOpenForEdit.Invoke(edGo, null));
            go1.hideFlags = HideFlags.None;

            Row("ed.isAppOpen.null", isAppOpen.Invoke(null, new object[] { null }));
            Row("ed.isAppOpen.sceneGo", isAppOpen.Invoke(null, new object[] { go1 }));

            var scriptAsset = AssetDatabase.LoadAssetAtPath<MonoScript>("Assets/Scripts/EditorToolsUtilsProbe.cs");
            if (scriptAsset != null)
            {
                edScript = Editor.CreateEditor(scriptAsset);
                Row("ed.isAppOpen.scriptAsset", isAppOpen.Invoke(null, new object[] { scriptAsset }));
                Row("ed.isEnabled.scriptAsset", isEnabled.Invoke(edScript, null));
                Row("ed.hasLarge.scriptAsset", hasLarge.Invoke(edScript, null));
            }
            var pkgAsset = AssetDatabase.LoadAssetAtPath<TextAsset>("Packages/com.unity.modules.imgui/package.json");
            if (pkgAsset != null)
            {
                edPkg = Editor.CreateEditor(pkgAsset);
                Row("ed.isAppOpen.pkgAsset", isAppOpen.Invoke(null, new object[] { pkgAsset }));
                Row("ed.isEnabled.pkgAsset", isEnabled.Invoke(edPkg, null));
                Row("ed.isOpen.pkgAsset", isOpenForEdit.Invoke(edPkg, null));
                Row("ed.hasLarge.pkgAsset", hasLarge.Invoke(edPkg, null));
            }

            // InternalSetHidden / InternalSetContextObject
            setHidden.Invoke(edSingle, new object[] { true });
            Row("ed.setHidden.true", hideField.GetValue(edSingle));
            setHidden.Invoke(edSingle, new object[] { false });
            Row("ed.setHidden.false", hideField.GetValue(edSingle));

            setCtx.Invoke(edSingle, new object[] { go2 });
            Row("ed.setCtx.context", edSingle.serializedObject.context == go2);
            setCtx.Invoke(edSingle, new object[] { go1 });
            Row("ed.setCtx.afterSo", (edSingle.serializedObject.context == go1) + "|" + (edSingle.serializedObject.context == go2));

            // isInspectorDirty & propertyViewer & OnForceReloadInspector
            Row("ed.dirty.init", dirtyProp.GetValue(edSingle));
            dirtyProp.SetValue(edSingle, true);
            Row("ed.dirty.setTrue", dirtyProp.GetValue(edSingle));
            dirtyProp.SetValue(edSingle, false);
            Row("ed.dirty.setFalse", dirtyProp.GetValue(edSingle));
            Row("ed.viewer.init", viewerProp.GetValue(edSingle) == null);
            Row("ed.forceReload", CatchTypeAndMessage(() => onForceReload.Invoke(edSingle, null)));

            // GetWorldBoundsOfTarget & IToolModeOwner (also with a MeshRenderer for non-zero bounds)
            var mf = go1.AddComponent<MeshFilter>();
            var mr = go1.AddComponent<MeshRenderer>();
            var mesh = new Mesh();
            mesh.vertices = new[] { new Vector3(-1f, -2f, -3f), new Vector3(3f, 4f, 5f), new Vector3(0f, 0f, 0f) };
            mesh.triangles = new[] { 0, 1, 2 };
            mesh.RecalculateBounds();
            mf.sharedMesh = mesh;
            go1.transform.position = new Vector3(10f, 0f, 0f);
            var mf2 = go2.AddComponent<MeshFilter>();
            go2.AddComponent<MeshRenderer>();
            mf2.sharedMesh = mesh;
            go2.transform.position = new Vector3(20f, 0f, 0f);
            Row("ed.bounds.go", Bnd((Bounds)getBounds.Invoke(edSingle, new object[] { go1 })));
            Row("ed.bounds.transform", Bnd((Bounds)getBounds.Invoke(edSingle, new object[] { go1.transform })));
            Row("ed.bounds.meshRenderer", Bnd((Bounds)getBounds.Invoke(edSingle, new object[] { mr })));
            Row("ed.bounds.so", Bnd((Bounds)getBounds.Invoke(edSingle, new object[] { soSingle })));
            var bareGo = new GameObject("EdBare");
            bareGo.transform.position = new Vector3(10f, 2f, 3f);
            Row("ed.bounds.noRenderer", Bnd((Bounds)getBounds.Invoke(edSingle, new object[] { bareGo.transform })));
            UnityEngine.Object.DestroyImmediate(bareGo);
            var toolModeOwnerType = editorAsm.GetType("UnityEditor.IToolModeOwner", true);
            var getTargetsBounds = toolModeOwnerType.GetMethod("GetWorldBoundsOfTargets");
            var survives = toolModeOwnerType.GetMethod("ModeSurvivesSelectionChange");
            var getId = toolModeOwnerType.GetMethod("GetInstanceID");
            var avail = toolModeOwnerType.GetProperty("areToolModesAvailable");
            Row("ed.tmo.bounds", Bnd((Bounds)getTargetsBounds.Invoke(edSingle, null)));
            edMultiT = Editor.CreateEditor(new UnityEngine.Object[] { go1.transform, go2.transform }, typeof(TUMultiEditor));
            Row("ed.tmo.boundsMulti", Bnd((Bounds)getTargetsBounds.Invoke(edMultiT, null)));
            UnityEngine.Object.DestroyImmediate(mesh);
            Row("ed.tmo.survives", survives.Invoke(edSingle, new object[] { 0 }));
            Row("ed.tmo.idMatches", (int)getId.Invoke(edSingle, null) == edSingle.GetInstanceID());
            Row("ed.tmo.avail", avail.GetValue(edSingle));
            if (edScript != null)
                Row("ed.tmo.availScript", avail.GetValue(edScript));

            // GetOptimizedGUIBlock / OnOptimizedInspectorGUI / CleanupPropertyEditor / OnPostIconGUI
            object[] optArgs = new object[] { false, true, 0f };
            bool optRet = (bool)getOpt.Invoke(edSingle, optArgs);
            Row("ed.optBlock", optRet + "|" + F((float)optArgs[2]));
            bool onOptRet = false;
            string onOptLog = CaptureLogs(() => onOptRet = (bool)onOpt.Invoke(edSingle, new object[] { Rect.zero }));
            Row("ed.onOpt", onOptRet + "|" + onOptLog);
            Row("ed.cleanupPropEd", CatchTypeAndMessage(() => cleanupProp.Invoke(edSingle, null)));
            Row("ed.onPostIconGui.init", postIconField.GetValue(null) == null);

            // Destroyed target -> IsEnabled false
            var tempGo = new GameObject("TempDestroyed");
            var edDestroyed = Editor.CreateEditor(tempGo);
            UnityEngine.Object.DestroyImmediate(tempGo);
            Row("ed.isEnabled.destroyed", isEnabled.Invoke(edDestroyed, null));
            UnityEngine.Object.DestroyImmediate(edDestroyed);

            // SerializedObjectNotCreatableException
            var excType = typeof(Editor).GetNestedType("SerializedObjectNotCreatableException", BindingFlags.NonPublic);
            var exc = (Exception)Activator.CreateInstance(excType, new object[] { "bad target" });
            Row("ed.soExc", exc.GetType().Name + "|" + exc.Message);
        }
        finally
        {
            if (edGo != null) UnityEngine.Object.DestroyImmediate(edGo);
            if (edSingle != null) UnityEngine.Object.DestroyImmediate(edSingle);
            if (edMulti != null) UnityEngine.Object.DestroyImmediate(edMulti);
            if (edMultiDerived != null) UnityEngine.Object.DestroyImmediate(edMultiDerived);
            if (edMultiT != null) UnityEngine.Object.DestroyImmediate(edMultiT);
            if (edScript != null) UnityEngine.Object.DestroyImmediate(edScript);
            if (edPkg != null) UnityEngine.Object.DestroyImmediate(edPkg);
            UnityEngine.Object.DestroyImmediate(soSingle);
            UnityEngine.Object.DestroyImmediate(soMulti);
            UnityEngine.Object.DestroyImmediate(go1);
            UnityEngine.Object.DestroyImmediate(go2);
        }
    }

    static void MeasureEditorGUIUtility(Assembly editorAsm)
    {
        var setCur = typeof(EditorGUIUtility).GetMethod("SetCurrentViewCursor", BindingFlags.NonPublic | BindingFlags.Static);
        var clrCur = typeof(EditorGUIUtility).GetMethod("ClearCurrentViewCursor", BindingFlags.NonPublic | BindingFlags.Static);
        Row("gui.setCursor", CaptureLogs(() => setCur.Invoke(null, new object[] { null, Vector2.zero, MouseCursor.Arrow })));
        Row("gui.clrCursor", CaptureLogs(() => clrCur.Invoke(null, null)));

        var loadIcon = typeof(EditorGUIUtility).GetMethod("LoadIconForSkin", BindingFlags.NonPublic | BindingFlags.Static);
        Row("gui.loadIcon.null", loadIcon.Invoke(null, new object[] { null, 0 }) == null);
        Row("gui.loadIcon.empty", loadIcon.Invoke(null, new object[] { "", 1 }) == null);
        var icLight = (Texture2D)loadIcon.Invoke(null, new object[] { "MoveTool", 0 });
        var icDark = (Texture2D)loadIcon.Invoke(null, new object[] { "MoveTool", 1 });
        var icMiss = (Texture2D)loadIcon.Invoke(null, new object[] { "DefinitelyMissingIcon_9999", 1 });
        Row("gui.loadIcon.moveLight", icLight == null ? "<null>" : icLight.name);
        Row("gui.loadIcon.moveDark", icDark == null ? "<null>" : icDark.name);
        Row("gui.loadIcon.missing", icMiss == null);

        // Obsolete RenderGameViewCameras overloads (check via reflection)
        var rgvcMethods = typeof(EditorGUIUtility).GetMethods(BindingFlags.Public | BindingFlags.Static)
            .Where(m => m.Name == "RenderGameViewCameras").OrderBy(m => m.GetParameters().Length).ToArray();
        Row("gui.rgvc.count", rgvcMethods.Length);
        foreach (var m in rgvcMethods)
        {
            var ps = m.GetParameters();
            var args = ps.Select(p => p.ParameterType.IsValueType ? Activator.CreateInstance(p.ParameterType) : null).ToArray();
            Row("gui.rgvc." + ps.Length, CatchTypeAndMessage(() => m.Invoke(null, args)));
        }
    }

    static void MeasureInternalEditorUtility(Assembly editorAsm)
    {
        // CountToString
        ulong[] counts = { 0, 1, 499, 500, 999, 1000, 1500, 499999, 500000, 1000000, 499999999, 500000000, 1000000000, 2500000000 };
        foreach (ulong c in counts)
            Row("ieu.count." + c, InternalEditorUtility.CountToString(c));

        // PassAndReturnVector2 / Color32
        Row("ieu.passV2", V2(InternalEditorUtility.PassAndReturnVector2(new Vector2(1.5f, -2.25f))));
        var c32 = InternalEditorUtility.PassAndReturnColor32(new Color32(10, 20, 30, 40));
        Row("ieu.passC32", $"{c32.r},{c32.g},{c32.b},{c32.a}");

        // GetApplicationExtensionForRuntimePlatform
        var getAppExt = typeof(InternalEditorUtility).GetMethod("GetApplicationExtensionForRuntimePlatform", BindingFlags.NonPublic | BindingFlags.Static);
        Row("ieu.appExt.osx", getAppExt.Invoke(null, new object[] { RuntimePlatform.OSXEditor }));
        Row("ieu.appExt.win", getAppExt.Invoke(null, new object[] { RuntimePlatform.WindowsEditor }));
        Row("ieu.appExt.linux", getAppExt.Invoke(null, new object[] { RuntimePlatform.LinuxEditor }));
        Row("ieu.appExt.android", getAppExt.Invoke(null, new object[] { RuntimePlatform.Android }));

        // IsScriptOrAssembly & GetAllScriptGUIDs & IsUnityAssembly
        var isScriptOrAsm = typeof(InternalEditorUtility).GetMethod("IsScriptOrAssembly", BindingFlags.NonPublic | BindingFlags.Static);
        var getAllScriptGuids = typeof(InternalEditorUtility).GetMethod("GetAllScriptGUIDs", BindingFlags.NonPublic | BindingFlags.Static);
        var isUnityAsm = typeof(InternalEditorUtility).GetMethod("IsUnityAssembly", BindingFlags.NonPublic | BindingFlags.Static);
        Row("ieu.isScript.null", isScriptOrAsm.Invoke(null, new object[] { null }));
        Row("ieu.isScript.empty", isScriptOrAsm.Invoke(null, new object[] { "" }));
        Row("ieu.isScript.cs", isScriptOrAsm.Invoke(null, new object[] { "Assets/Foo.cs" }));
        Row("ieu.isScript.csUpper", isScriptOrAsm.Invoke(null, new object[] { "Assets/FOO.CS" }));
        Row("ieu.isScript.txt", isScriptOrAsm.Invoke(null, new object[] { "Assets/Foo.txt" }));
        Row("ieu.isScript.missingDll", isScriptOrAsm.Invoke(null, new object[] { "Assets/Missing_999.dll" }));
        Row("ieu.isScript.managedDll", isScriptOrAsm.Invoke(null, new object[] { typeof(GameObject).Assembly.Location }));

        var guids = ((IEnumerable<string>)getAllScriptGuids.Invoke(null, null)).ToList();
        string probeGuid = AssetDatabase.AssetPathToGUID("Assets/Scripts/EditorToolsUtilsProbe.cs");
        Row("ieu.scriptGuids.hasProbe", guids.Contains(probeGuid));
        Row("ieu.scriptGuids.noPkg", !guids.Any(g => AssetDatabase.GUIDToAssetPath(g).StartsWith("Packages/", StringComparison.OrdinalIgnoreCase)));

        Row("ieu.isUnityAsm.go", isUnityAsm.Invoke(null, new object[] { typeof(GameObject) }));
        Row("ieu.isUnityAsm.ed", isUnityAsm.Invoke(null, new object[] { typeof(Editor) }));
        Row("ieu.isUnityAsm.str", isUnityAsm.Invoke(null, new object[] { typeof(string) }));
        Row("ieu.isUnityAsm.probe", isUnityAsm.Invoke(null, new object[] { typeof(EditorToolsUtilsProbe) }));

        // Sorting layers
        var getSlCount = typeof(InternalEditorUtility).GetMethod("GetSortingLayerCount", BindingFlags.NonPublic | BindingFlags.Static);
        var getSlName = typeof(InternalEditorUtility).GetMethod("GetSortingLayerName", BindingFlags.NonPublic | BindingFlags.Static);
        var getSlId = typeof(InternalEditorUtility).GetMethod("GetSortingLayerUniqueID", BindingFlags.NonPublic | BindingFlags.Static);
        var getSlFromId = typeof(InternalEditorUtility).GetMethod("GetSortingLayerNameFromUniqueID", BindingFlags.NonPublic | BindingFlags.Static);
        var getSlLocked = typeof(InternalEditorUtility).GetMethod("GetSortingLayerLocked", BindingFlags.NonPublic | BindingFlags.Static);
        var isSlDef = typeof(InternalEditorUtility).GetMethod("IsSortingLayerDefault", BindingFlags.NonPublic | BindingFlags.Static);
        var slNamesProp = typeof(InternalEditorUtility).GetProperty("sortingLayerNames", BindingFlags.NonPublic | BindingFlags.Static);
        var slIdsProp = typeof(InternalEditorUtility).GetProperty("sortingLayerUniqueIDs", BindingFlags.NonPublic | BindingFlags.Static);
        Row("ieu.sl.count", getSlCount.Invoke(null, null));
        Row("ieu.sl.name0", getSlName.Invoke(null, new object[] { 0 }));
        Row("ieu.sl.nameOob", getSlName.Invoke(null, new object[] { 99 }));
        Row("ieu.sl.nameNeg", getSlName.Invoke(null, new object[] { -1 }));
        Row("ieu.sl.id0", getSlId.Invoke(null, new object[] { 0 }));
        Row("ieu.sl.idOob", getSlId.Invoke(null, new object[] { 99 }));
        Row("ieu.sl.fromId0", getSlFromId.Invoke(null, new object[] { 0 }));
        Row("ieu.sl.fromIdBad", getSlFromId.Invoke(null, new object[] { 999999 }));
        Row("ieu.sl.locked0", getSlLocked.Invoke(null, new object[] { 0 }));
        Row("ieu.sl.isDef0", isSlDef.Invoke(null, new object[] { 0 }));
        Row("ieu.sl.isDefOob", isSlDef.Invoke(null, new object[] { 99 }));
        Row("ieu.sl.names", string.Join(",", (string[])slNamesProp.GetValue(null)));
        Row("ieu.sl.ids", string.Join(",", (int[])slIdsProp.GetValue(null)));

        // expandedProjectWindowItems
        var origExp = InternalEditorUtility.expandedProjectWindowItems;
        Row("ieu.exp.initNonNull", origExp != null);
        InternalEditorUtility.expandedProjectWindowItems = new[] { 101, 202 };
        Row("ieu.exp.afterSet", string.Join(",", InternalEditorUtility.expandedProjectWindowItems));
        InternalEditorUtility.expandedProjectWindowItems = Array.Empty<int>();
        Row("ieu.exp.afterEmpty", InternalEditorUtility.expandedProjectWindowItems.Length);
        Row("ieu.exp.setNull", CatchTypeAndMessage(() => InternalEditorUtility.expandedProjectWindowItems = null) + "|len=" + (InternalEditorUtility.expandedProjectWindowItems?.Length ?? -1));
        InternalEditorUtility.expandedProjectWindowItems = origExp;

        // Screen dimensions
        Row("ieu.screen.def", F(InternalEditorUtility.defaultScreenWidth) + "x" + F(InternalEditorUtility.defaultScreenHeight));
        Row("ieu.screen.web", F(InternalEditorUtility.defaultWebScreenWidth) + "x" + F(InternalEditorUtility.defaultWebScreenHeight));
        Row("ieu.screen.remote", F(InternalEditorUtility.remoteScreenWidth) + "x" + F(InternalEditorUtility.remoteScreenHeight));

        // RequestScriptReload triggers a domain reload in Unity Editor, tested in unit tests.

        // DetermineDepthOrder
        var r1 = new GameObject("DO_R1");
        var r2 = new GameObject("DO_R2");
        var c1 = new GameObject("DO_C1");
        var c2 = new GameObject("DO_C2");
        var c3 = new GameObject("DO_C3");
        var r2c1 = new GameObject("DO_R2C1");
        var gc1 = new GameObject("DO_GC1");
        var gc2 = new GameObject("DO_GC2");
        var ggc1 = new GameObject("DO_GGC1");
        try
        {
            c1.transform.SetParent(r1.transform);
            c2.transform.SetParent(r1.transform);
            c3.transform.SetParent(r1.transform);
            r2c1.transform.SetParent(r2.transform);
            gc1.transform.SetParent(c1.transform);
            gc2.transform.SetParent(c2.transform);
            ggc1.transform.SetParent(gc1.transform);
            Row("ieu.depth.same", InternalEditorUtility.DetermineDepthOrder(r1.transform, r1.transform));
            Row("ieu.depth.parentChild", InternalEditorUtility.DetermineDepthOrder(r1.transform, c1.transform));
            Row("ieu.depth.childParent", InternalEditorUtility.DetermineDepthOrder(c1.transform, r1.transform));
            Row("ieu.depth.rootGrand", InternalEditorUtility.DetermineDepthOrder(r1.transform, gc1.transform));
            Row("ieu.depth.grandRoot", InternalEditorUtility.DetermineDepthOrder(gc1.transform, r1.transform));
            Row("ieu.depth.sibAB", InternalEditorUtility.DetermineDepthOrder(c1.transform, c2.transform));
            Row("ieu.depth.sibBA", InternalEditorUtility.DetermineDepthOrder(c2.transform, c1.transform));
            Row("ieu.depth.sib02", InternalEditorUtility.DetermineDepthOrder(c1.transform, c3.transform));
            Row("ieu.depth.sib20", InternalEditorUtility.DetermineDepthOrder(c3.transform, c1.transform));
            Row("ieu.depth.diffRootChildren", InternalEditorUtility.DetermineDepthOrder(c1.transform, r2c1.transform));
            Row("ieu.depth.gcVsUncle", InternalEditorUtility.DetermineDepthOrder(gc1.transform, c2.transform));
            Row("ieu.depth.uncleVsGc", InternalEditorUtility.DetermineDepthOrder(c2.transform, gc1.transform));
            Row("ieu.depth.cousins", InternalEditorUtility.DetermineDepthOrder(gc1.transform, gc2.transform));
            Row("ieu.depth.deepCousin", InternalEditorUtility.DetermineDepthOrder(ggc1.transform, gc2.transform));
            Row("ieu.depth.cousinDeep", InternalEditorUtility.DetermineDepthOrder(gc2.transform, ggc1.transform));
            Row("ieu.depth.rootsAB", InternalEditorUtility.DetermineDepthOrder(r1.transform, r2.transform));
            Row("ieu.depth.rootsBA", InternalEditorUtility.DetermineDepthOrder(r2.transform, r1.transform));
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(r1);
            UnityEngine.Object.DestroyImmediate(r2);
        }

        // DetectDotNetDll / IsDotNetDll / IsDotNet4Dll
        var isDotNet = typeof(InternalEditorUtility).GetMethod("IsDotNetDll", BindingFlags.NonPublic | BindingFlags.Static);
        Row("ieu.dll.null", InternalEditorUtility.DetectDotNetDll(null) + "|" + isDotNet.Invoke(null, new object[] { null }) + "|" + InternalEditorUtility.IsDotNet4Dll(null));
        Row("ieu.dll.empty", InternalEditorUtility.DetectDotNetDll("") + "|" + isDotNet.Invoke(null, new object[] { "" }) + "|" + InternalEditorUtility.IsDotNet4Dll(""));
        Row("ieu.dll.missing", InternalEditorUtility.DetectDotNetDll("Assets/missing_xyz_999.dll") + "|" + isDotNet.Invoke(null, new object[] { "Assets/missing_xyz_999.dll" }) + "|" + InternalEditorUtility.IsDotNet4Dll("Assets/missing_xyz_999.dll"));
        string tmpTxt = Path.Combine(Path.GetTempPath(), "unbound_dll_probe_" + Guid.NewGuid().ToString("N") + ".txt");
        try
        {
            File.WriteAllText(tmpTxt, "not a dll at all");
            Row("ieu.dll.text", InternalEditorUtility.DetectDotNetDll(tmpTxt) + "|" + isDotNet.Invoke(null, new object[] { tmpTxt }) + "|" + InternalEditorUtility.IsDotNet4Dll(tmpTxt));
        }
        finally { try { File.Delete(tmpTxt); } catch { } }
        string managedPath = typeof(GameObject).Assembly.Location;
        Row("ieu.dll.managed", InternalEditorUtility.DetectDotNetDll(managedPath) + "|" + isDotNet.Invoke(null, new object[] { managedPath }) + "|" + InternalEditorUtility.IsDotNet4Dll(managedPath));
    }

    static void MeasureEditorUtility(Assembly editorAsm)
    {
        // IsValidUnityYAML
        Row("eu.yaml.null", EditorUtility.IsValidUnityYAML(null));
        Row("eu.yaml.empty", EditorUtility.IsValidUnityYAML(""));
        Row("eu.yaml.plain", EditorUtility.IsValidUnityYAML("hello world"));
        Row("eu.yaml.headerOnly", EditorUtility.IsValidUnityYAML("%YAML 1.1\n"));
        Row("eu.yaml.headerTag", EditorUtility.IsValidUnityYAML("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n"));
        Row("eu.yaml.validGo", EditorUtility.IsValidUnityYAML("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Test\n"));
        Row("eu.yaml.noHeaderDoc", EditorUtility.IsValidUnityYAML("--- !u!1 &1\nGameObject:\n  m_Name: Test\n"));
        Row("eu.yaml.malformed", EditorUtility.IsValidUnityYAML("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\n  : : : [unclosed\n"));
        Row("eu.yaml.tabIndent", EditorUtility.IsValidUnityYAML("a:\n\tb: 1\n"));
        Row("eu.yaml.tabSecondKey", EditorUtility.IsValidUnityYAML("a: 1\n\tb: 2\n"));
        Row("eu.yaml.unclosedQuote", EditorUtility.IsValidUnityYAML("a: \"hello\n"));
        Row("eu.yaml.unclosedQuoteStart", EditorUtility.IsValidUnityYAML("\"hello\n"));
        Row("eu.yaml.unclosedSingleQuote", EditorUtility.IsValidUnityYAML("a: 'hello\n"));
        Row("eu.yaml.unclosedBrace", EditorUtility.IsValidUnityYAML("a: {x: 1\n"));
        Row("eu.yaml.unclosedBracket", EditorUtility.IsValidUnityYAML("a: [1, 2\n"));
        Row("eu.yaml.badIndent", EditorUtility.IsValidUnityYAML("a: 1\n  b: 2\n c: 3\n"));
        Row("eu.yaml.doubleColon", EditorUtility.IsValidUnityYAML("a: : b\n"));
        Row("eu.yaml.whitespaceOnly", EditorUtility.IsValidUnityYAML("   \n"));
        Row("eu.yaml.docUnclosedQuote", EditorUtility.IsValidUnityYAML("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: \"unclosed\n"));
        Row("eu.yaml.extraCloseBrace", EditorUtility.IsValidUnityYAML("a: }\n"));
        Row("eu.yaml.extraCloseBracket", EditorUtility.IsValidUnityYAML("a: ]\n"));
        Row("eu.yaml.mismatchedFlow", EditorUtility.IsValidUnityYAML("a: {]\n"));
        Row("eu.yaml.quotedBrace", EditorUtility.IsValidUnityYAML("a: \"{\"\n"));
        Row("eu.yaml.commentBrace", EditorUtility.IsValidUnityYAML("a: # {\n"));
        Row("eu.yaml.badDirective", EditorUtility.IsValidUnityYAML("%YAML 9.9\n--- !u!1 &1\n"));
        Row("eu.yaml.apostropheInFlow", EditorUtility.IsValidUnityYAML("a: {name: Player's, x: 1}\n"));
        Row("eu.yaml.apostropheThenUnclosed", EditorUtility.IsValidUnityYAML("m_Name: Player's\nm_Bad: {unclosed\n"));
        Row("eu.yaml.unclosedQuoteThenBrace", EditorUtility.IsValidUnityYAML("a: \"hello\nb: {x: 1\n"));
        Row("eu.yaml.unclosedSingleThenBrace", EditorUtility.IsValidUnityYAML("a: 'hello\nb: {x: 1\n"));
        Row("eu.yaml.escapedQuoteBrace", EditorUtility.IsValidUnityYAML("a: \"\\\"{\"\n"));

        // CollectDeepHierarchy
        var root = new GameObject("CDH_Root");
        var child = new GameObject("CDH_Child");
        var grand = new GameObject("CDH_Grand");
        var so = ScriptableObject.CreateInstance<TUHelperSO>();
        so.name = "CDH_SO";
        try
        {
            child.transform.SetParent(root.transform);
            grand.transform.SetParent(child.transform);
            child.AddComponent<MeshFilter>();

            Row("eu.cdh.null", CatchTypeAndMessage(() =>
            {
                var r = EditorUtility.CollectDeepHierarchy(null);
                Row("eu.cdh.null.len", r == null ? -1 : r.Length);
            }));
            Row("eu.cdh.empty", EditorUtility.CollectDeepHierarchy(Array.Empty<UnityEngine.Object>()).Length);

            string Describe(UnityEngine.Object[] arr) =>
                string.Join(",", arr.Select(o => o == null ? "<null>" : (o.GetType().Name + ":" + o.name)).OrderBy(s => s, StringComparer.Ordinal));

            Row("eu.cdh.root", Describe(EditorUtility.CollectDeepHierarchy(new UnityEngine.Object[] { root })));
            Row("eu.cdh.rootAndChild", Describe(EditorUtility.CollectDeepHierarchy(new UnityEngine.Object[] { root, child })));
            Row("eu.cdh.component", Describe(EditorUtility.CollectDeepHierarchy(new UnityEngine.Object[] { child.transform })));
            Row("eu.cdh.withNull", Describe(EditorUtility.CollectDeepHierarchy(new UnityEngine.Object[] { null, so })));
            Row("eu.cdh.so", Describe(EditorUtility.CollectDeepHierarchy(new UnityEngine.Object[] { so })));

            // SetCameraAnimateMaterials / Time
            var cam = root.AddComponent<Camera>();
            Row("eu.camAnim.ok", CaptureLogs(() =>
            {
                EditorUtility.SetCameraAnimateMaterials(cam, true);
                EditorUtility.SetCameraAnimateMaterialsTime(cam, 1.5f);
                EditorUtility.SetCameraAnimateMaterials(cam, false);
            }));
            Row("eu.camAnim.null", CatchTypeAndMessage(() => EditorUtility.SetCameraAnimateMaterials(null, true)));
            Row("eu.camAnimTime.null", CatchTypeAndMessage(() => EditorUtility.SetCameraAnimateMaterialsTime(null, 1f)));

            // SetSelectedRenderState / SetSelectedWireframeHidden
            var rend = root.AddComponent<MeshRenderer>();
            Row("eu.selState.ok", CaptureLogs(() =>
            {
                EditorUtility.SetSelectedRenderState(rend, EditorSelectedRenderState.Hidden);
                EditorUtility.SetSelectedRenderState(rend, EditorSelectedRenderState.Wireframe | EditorSelectedRenderState.Highlight);
            }));
            Row("eu.selState.null", CatchTypeAndMessage(() => EditorUtility.SetSelectedRenderState(null, EditorSelectedRenderState.Hidden)));
            var setWf = typeof(EditorUtility).GetMethod("SetSelectedWireframeHidden", BindingFlags.Public | BindingFlags.Static);
            Row("eu.selWf.ok", CaptureLogs(() => setWf.Invoke(null, new object[] { rend, true })));

            // WarnPrefab in batch mode on non-prefab GO, prefab asset, and prefab instance (null crashes natively in Unity)
            Row("eu.warnPrefab.go", CaptureLogs(() => Row("eu.warnPrefab.go.val", EditorUtility.WarnPrefab(root, "T", "W", "OK"))));
            const string tmpPrefabPath = "Assets/_TempWarnPrefab.prefab";
            GameObject prefabSrc = new GameObject("WarnPrefabSrc");
            GameObject prefabInst = null;
            try
            {
                var prefabAsset = PrefabUtility.SaveAsPrefabAsset(prefabSrc, tmpPrefabPath);
                if (prefabAsset != null)
                {
                    Row("eu.warnPrefab.asset", CaptureLogs(() => Row("eu.warnPrefab.asset.val", EditorUtility.WarnPrefab(prefabAsset, "T", "W", "OK"))));
                    prefabInst = (GameObject)PrefabUtility.InstantiatePrefab(prefabAsset);
                    Row("eu.warnPrefab.instance", CaptureLogs(() => Row("eu.warnPrefab.instance.val", EditorUtility.WarnPrefab(prefabInst, "T", "W", "OK"))));
                }
            }
            finally
            {
                if (prefabInst != null) UnityEngine.Object.DestroyImmediate(prefabInst);
                UnityEngine.Object.DestroyImmediate(prefabSrc);
                if (!string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(tmpPrefabPath)))
                    AssetDatabase.DeleteAsset(tmpPrefabPath);
            }
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(root);
            UnityEngine.Object.DestroyImmediate(so);
        }
    }
#endif
}

public class TUHelperSO : ScriptableObject { }
public class TUSingleSO : ScriptableObject { public int v; }
public class TUMultiSO : ScriptableObject { public int v; }

#if UNITY_EDITOR
public class TUSingleEditor : Editor { }
[CanEditMultipleObjects]
public class TUMultiEditor : Editor { }
public class TUMultiDerivedEditor : TUMultiEditor { }
#endif
