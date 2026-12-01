using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;

public static class EditorSnapMenuProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();
    const BindingFlags k_AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    const BindingFlags k_AnyInstance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

    [MenuItem("Slice12Menu/ItemA _g", false, 10)]
    static void MenuItemA() { }

    [MenuItem("Slice12Menu/ItemB %#k", false, 20)]
    static void MenuItemB() { }

    [MenuItem("Slice12Menu/Sub/Later", false, 50)]
    static void MenuSubLater() { }

    [MenuItem("Slice12Menu/Sub/Nested", false, 30)]
    static void MenuSubNested() { }

    [MenuItem("Slice12Menu/Sub/Earlier", false, 15)]
    static void MenuSubEarlier() { }

    [MenuItem("Slice12Menu/Plain", false, 40)]
    static void MenuPlain() { }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("EDITORSNAPMENU_PROBE_OUT");
        if (string.IsNullOrEmpty(output)) return;
        try { Record(); }
        catch (Exception e) { Row("probe.error", e.ToString()); }
        finally { Finish(output); }
    }

    static void Finish(string output)
    {
        s_Rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(output);
        File.WriteAllText(Path.Combine(output, "values.jsonl"), s_Rows.ToString());
        EditorApplication.Exit(0);
    }

    static void Record()
    {
        RecordSavedPrefs();
        RecordSnapAndGridSettings();
        RecordGridSnappingAndHandles();
        RecordUnsupportedRemaining();
        RecordMenuAndScriptingMenuItem();
    }

    static void RecordSavedPrefs()
    {
        var asm = typeof(EditorApplication).Assembly;
        var savedBoolType = asm.GetType("UnityEditor.SavedBool");
        var savedFloatType = asm.GetType("UnityEditor.SavedFloat");
        var savedIntType = asm.GetType("UnityEditor.SavedInt");

        const string kBool = "Slice12Probe.SavedBool";
        const string kFloat = "Slice12Probe.SavedFloat";
        const string kInt = "Slice12Probe.SavedInt";
        const string kLazy = "Slice12Probe.SavedIntLazy";

        EditorPrefs.DeleteKey(kBool);
        EditorPrefs.DeleteKey(kFloat);
        EditorPrefs.DeleteKey(kInt);
        EditorPrefs.DeleteKey(kLazy);
        try
        {
            var sb = Activator.CreateInstance(savedBoolType, kBool, true);
            var sbVal = savedBoolType.GetProperty("value", k_AnyInstance);
            var sbImp = savedBoolType.GetMethod("op_Implicit", k_AnyStatic);
            Row("saved.bool.hasKey_after_ctor", EditorPrefs.HasKey(kBool));
            Row("saved.bool.initial", (bool)sbVal.GetValue(sb));
            Row("saved.bool.implicit", (bool)sbImp.Invoke(null, new[] { sb }));
            Row("saved.bool.hasKey_after_get", EditorPrefs.HasKey(kBool));
            sbVal.SetValue(sb, true); // same value
            Row("saved.bool.hasKey_after_same_set", EditorPrefs.HasKey(kBool));
            sbVal.SetValue(sb, false); // changed value
            Row("saved.bool.after_set", (bool)sbVal.GetValue(sb));
            Row("saved.bool.hasKey_after_diff_set", EditorPrefs.HasKey(kBool));
            Row("saved.bool.pref_value", EditorPrefs.GetBool(kBool, true));
            var sb2 = Activator.CreateInstance(savedBoolType, kBool, true);
            Row("saved.bool.reloaded", (bool)sbVal.GetValue(sb2));

            var sf = Activator.CreateInstance(savedFloatType, kFloat, 2.5f);
            var sfVal = savedFloatType.GetProperty("value", k_AnyInstance);
            var sfImp = savedFloatType.GetMethod("op_Implicit", k_AnyStatic);
            Row("saved.float.initial", (float)sfVal.GetValue(sf));
            Row("saved.float.implicit", (float)sfImp.Invoke(null, new[] { sf }));
            sfVal.SetValue(sf, 2.5f);
            Row("saved.float.hasKey_after_same_set", EditorPrefs.HasKey(kFloat));
            sfVal.SetValue(sf, 7.25f);
            Row("saved.float.after_set", (float)sfVal.GetValue(sf));
            Row("saved.float.pref_value", EditorPrefs.GetFloat(kFloat, 0f));
            var sf2 = Activator.CreateInstance(savedFloatType, kFloat, 1f);
            Row("saved.float.reloaded", (float)sfVal.GetValue(sf2));

            var si = Activator.CreateInstance(savedIntType, kInt, 11);
            var siVal = savedIntType.GetProperty("value", k_AnyInstance);
            var siImp = savedIntType.GetMethod("op_Implicit", k_AnyStatic);
            Row("saved.int.initial", (int)siVal.GetValue(si));
            Row("saved.int.implicit", (int)siImp.Invoke(null, new[] { si }));
            siVal.SetValue(si, 11);
            Row("saved.int.hasKey_after_same_set", EditorPrefs.HasKey(kInt));
            siVal.SetValue(si, -42);
            Row("saved.int.after_set", (int)siVal.GetValue(si));
            Row("saved.int.pref_value", EditorPrefs.GetInt(kInt, 0));
            var si2 = Activator.CreateInstance(savedIntType, kInt, 99);
            Row("saved.int.reloaded", (int)siVal.GetValue(si2));

            // Lazy load check: construct before EditorPrefs key is set, then set key before first read.
            var siLazy = Activator.CreateInstance(savedIntType, kLazy, 5);
            EditorPrefs.SetInt(kLazy, 77);
            Row("saved.int.lazy_read", (int)siVal.GetValue(siLazy));
        }
        finally
        {
            EditorPrefs.DeleteKey(kBool);
            EditorPrefs.DeleteKey(kFloat);
            EditorPrefs.DeleteKey(kInt);
            EditorPrefs.DeleteKey(kLazy);
        }
    }

    static void RecordSnapAndGridSettings()
    {
        var asm = typeof(EditorApplication).Assembly;
        var snapSettingsType = asm.GetType("UnityEditor.SnapSettings");
        var gridSettingsType = asm.GetType("UnityEditor.GridSettings");
        var essType = typeof(EditorSnapSettings);

        bool hadX = EditorPrefs.HasKey("GridSizeX"); float oldX = EditorPrefs.GetFloat("GridSizeX", 1f);
        bool hadY = EditorPrefs.HasKey("GridSizeY"); float oldY = EditorPrefs.GetFloat("GridSizeY", 1f);
        bool hadZ = EditorPrefs.HasKey("GridSizeZ"); float oldZ = EditorPrefs.GetFloat("GridSizeZ", 1f);
        bool hadM = EditorPrefs.HasKey("GridMultiplier"); int oldM = EditorPrefs.GetInt("GridMultiplier", 0);

        bool origGridSnap = EditorSnapSettings.gridSnapEnabled;
        bool origSnap = EditorSnapSettings.snapEnabled;
        float origRot = EditorSnapSettings.rotate;
        float origScale = EditorSnapSettings.scale;
        Tool origTool = Tools.current;
        PivotRotation origPivotRot = Tools.pivotRotation;

        try
        {
            // Normalize to defaults before measuring.
            EditorSnapSettings.ResetSnapSettings();
            EditorSnapSettings.snapEnabled = false;
            gridSettingsType.GetMethod("ResetGridSettings", k_AnyStatic).Invoke(null, null);

            // SnapSettings defaults & constants.
            Row("snapSettings.const.gridSnap", (bool)snapSettingsType.GetField("defaultGridSnapEnabled", k_AnyStatic).GetValue(null));
            Row("snapSettings.const.rot", (float)snapSettingsType.GetField("defaultRotation", k_AnyStatic).GetValue(null));
            Row("snapSettings.const.scale", (float)snapSettingsType.GetField("defaultScale", k_AnyStatic).GetValue(null));
            var ss = Activator.CreateInstance(snapSettingsType);
            Row("snapSettings.ctor.snapToGrid", (bool)snapSettingsType.GetProperty("snapToGrid", k_AnyInstance).GetValue(ss));
            Row("snapSettings.ctor.rotation", (float)snapSettingsType.GetProperty("rotation", k_AnyInstance).GetValue(ss));
            Row("snapSettings.ctor.scale", (float)snapSettingsType.GetProperty("scale", k_AnyInstance).GetValue(ss));

            // EditorSnapSettings defaults.
            var activeToolGridProp = essType.GetProperty("activeToolGridSnapEnabled", k_AnyStatic);
            var vertexSnapProp = essType.GetProperty("vertexSnapActive", k_AnyStatic);
            var hotkeyProp = essType.GetProperty("hotkeyActive", k_AnyStatic);
            var rotChangedField = essType.GetField("rotateChanged", k_AnyStatic);
            var scaleChangedField = essType.GetField("scaleChanged", k_AnyStatic);

            Row("ess.default.gridSnapEnabled", EditorSnapSettings.gridSnapEnabled);
            Row("ess.default.snapEnabled", EditorSnapSettings.snapEnabled);
            Row("ess.default.gridSize", Vec3(EditorSnapSettings.gridSize));
            Row("ess.default.move", Vec3(EditorSnapSettings.move));
            Row("ess.default.rotate", EditorSnapSettings.rotate);
            Row("ess.default.scale", EditorSnapSettings.scale);
            Row("ess.default.vertexSnapActive", (bool)vertexSnapProp.GetValue(null));
            Row("ess.default.hotkeyActive", (bool)hotkeyProp.GetValue(null));

            // Tool interaction with activeToolGridSnapEnabled / gridSnapActive / incrementalSnapActive.
            EditorSnapSettings.snapEnabled = true;
            EditorSnapSettings.gridSnapEnabled = true;
            foreach (PivotRotation pr in new[] { PivotRotation.Local, PivotRotation.Global })
            {
                Tools.pivotRotation = pr;
                foreach (Tool tool in new[] { Tool.Move, Tool.Rotate, Tool.Scale, Tool.Rect, Tool.Transform, Tool.View, Tool.None })
                {
                    Tools.current = tool;
                    Row("ess." + pr + "." + tool + ".activeToolGrid", (bool)activeToolGridProp.GetValue(null));
                    Row("ess." + pr + "." + tool + ".gridSnapActive", EditorSnapSettings.gridSnapActive);
                    Row("ess." + pr + "." + tool + ".incSnapActive", EditorSnapSettings.incrementalSnapActive);
                }
            }
            Tools.pivotRotation = PivotRotation.Global;
            Tools.current = Tool.Move;
            EditorSnapSettings.gridSnapEnabled = false;
            Row("ess.move_nogrid.gridSnapActive", EditorSnapSettings.gridSnapActive);
            Row("ess.move_nogrid.incSnapActive", EditorSnapSettings.incrementalSnapActive);
            EditorSnapSettings.snapEnabled = false;
            Row("ess.move_nosnap.gridSnapActive", EditorSnapSettings.gridSnapActive);
            Row("ess.move_nosnap.incSnapActive", EditorSnapSettings.incrementalSnapActive);

            // Events: gridSnapEnabledChanged, snapEnabledChanged, rotateChanged, scaleChanged.
            EditorSnapSettings.gridSnapEnabled = true;
            EditorSnapSettings.snapEnabled = false;
            int gCount = 0, sCount = 0, rCount = 0, scCount = 0;
            float lastRot = -1f, lastScale = -1f;
            Action onG = () => gCount++;
            Action onS = () => sCount++;
            Action<float> onR = v => { rCount++; lastRot = v; };
            Action<float> onSc = v => { scCount++; lastScale = v; };
            EditorSnapSettings.gridSnapEnabledChanged += onG;
            EditorSnapSettings.snapEnabledChanged += onS;
            rotChangedField.SetValue(null, Delegate.Combine((Delegate)rotChangedField.GetValue(null), onR));
            scaleChangedField.SetValue(null, Delegate.Combine((Delegate)scaleChangedField.GetValue(null), onSc));
            try
            {
                EditorSnapSettings.gridSnapEnabled = false;
                EditorSnapSettings.gridSnapEnabled = false; // same value
                Row("ess.events.gridSnap_count", gCount);

                EditorSnapSettings.snapEnabled = true;
                EditorSnapSettings.snapEnabled = true; // same value
                Row("ess.events.snap_count", sCount);

                EditorSnapSettings.rotate = 30f;
                EditorSnapSettings.rotate = 30f; // same value
                EditorSnapSettings.rotate = 45f;
                Row("ess.events.rot_count", rCount);
                Row("ess.events.rot_last", lastRot);

                EditorSnapSettings.scale = 2.5f;
                EditorSnapSettings.scale = 2.5f; // same value
                EditorSnapSettings.scale = 0.5f;
                Row("ess.events.scale_count", scCount);
                Row("ess.events.scale_last", lastScale);

                // ResetSnapSettings behavior.
                int gBefore = gCount, sBefore = sCount, rBefore = rCount, scBefore = scCount;
                EditorSnapSettings.gridSize = new Vector3(2f, 3f, 4f);
                EditorSnapSettings.ResetSnapSettings();
                Row("ess.reset.gridSnapEnabled", EditorSnapSettings.gridSnapEnabled);
                Row("ess.reset.snapEnabled", EditorSnapSettings.snapEnabled);
                Row("ess.reset.rotate", EditorSnapSettings.rotate);
                Row("ess.reset.scale", EditorSnapSettings.scale);
                Row("ess.reset.gridSize", Vec3(EditorSnapSettings.gridSize));
                Row("ess.reset.events_fired", (gCount - gBefore) + "," + (sCount - sBefore) + "," + (rCount - rBefore) + "," + (scCount - scBefore));
            }
            finally
            {
                EditorSnapSettings.gridSnapEnabledChanged -= onG;
                EditorSnapSettings.snapEnabledChanged -= onS;
                rotChangedField.SetValue(null, Delegate.Remove((Delegate)rotChangedField.GetValue(null), onR));
                scaleChangedField.SetValue(null, Delegate.Remove((Delegate)scaleChangedField.GetValue(null), onSc));
            }

            // GridSettings: size, move alias, linked, clamping, sizeMultiplier, sizeChanged, ResetSizeMultiplier, ResetGridSettings.
            var gsSizeProp = gridSettingsType.GetProperty("size", k_AnyStatic);
            var gsLinkedProp = gridSettingsType.GetProperty("linked", k_AnyStatic);
            var gsMulProp = gridSettingsType.GetProperty("sizeMultiplier", k_AnyStatic);
            var gsSizeChangedEvt = gridSettingsType.GetEvent("sizeChanged", k_AnyStatic);
            var gsResetMul = gridSettingsType.GetMethod("ResetSizeMultiplier", k_AnyStatic);
            var gsResetAll = gridSettingsType.GetMethod("ResetGridSettings", k_AnyStatic);

            Row("grid.const.defaultGridSize", (float)gridSettingsType.GetField("defaultGridSize", k_AnyStatic).GetValue(null));

            int sizeEvtCount = 0;
            Vector3 lastSizeEvt = Vector3.zero;
            Action<Vector3> onSize = v => { sizeEvtCount++; lastSizeEvt = v; };
            gsSizeChangedEvt.GetAddMethod(true).Invoke(null, new object[] { onSize });
            try
            {
                gsResetAll.Invoke(null, null);
                sizeEvtCount = 0;
                EditorSnapSettings.move = new Vector3(2f, 2f, 2f);
                Row("grid.move_alias", Vec3(EditorSnapSettings.gridSize));
                Row("grid.linked_true", (bool)gsLinkedProp.GetValue(null));
                Row("grid.size_evt_count_1", sizeEvtCount);
                Row("grid.size_evt_val_1", Vec3(lastSizeEvt));

                // Same value should not fire sizeChanged.
                EditorSnapSettings.gridSize = new Vector3(2f, 2f, 2f);
                Row("grid.size_evt_count_same", sizeEvtCount);

                // Non-uniform -> linked false.
                EditorSnapSettings.gridSize = new Vector3(2f, 3f, 4f);
                Row("grid.linked_false", (bool)gsLinkedProp.GetValue(null));

                // Clamping min/max.
                EditorSnapSettings.gridSize = new Vector3(-5f, 2000f, 512f);
                Row("grid.clamped", Vec3(EditorSnapSettings.gridSize));

                // Multiplier positive & negative.
                EditorSnapSettings.gridSize = new Vector3(2f, 4f, 8f);
                Row("grid.mul_after_size_set", (int)gsMulProp.GetValue(null));
                int beforeMul = sizeEvtCount;
                gsMulProp.SetValue(null, 2);
                Row("grid.size_mul_pos2", Vec3((Vector3)gsSizeProp.GetValue(null)));
                Row("grid.mul_evt_pos2", sizeEvtCount - beforeMul);
                gsMulProp.SetValue(null, 2); // same multiplier
                Row("grid.mul_evt_same", sizeEvtCount - beforeMul);
                gsMulProp.SetValue(null, -1);
                Row("grid.size_mul_neg1", Vec3((Vector3)gsSizeProp.GetValue(null)));

                int beforeResetMul = sizeEvtCount;
                gsResetMul.Invoke(null, null);
                Row("grid.after_reset_mul_val", (int)gsMulProp.GetValue(null));
                Row("grid.after_reset_mul_size", Vec3((Vector3)gsSizeProp.GetValue(null)));
                Row("grid.after_reset_mul_evt", sizeEvtCount - beforeResetMul);

                gsResetAll.Invoke(null, null);
                Row("grid.after_reset_all", Vec3(EditorSnapSettings.gridSize));
            }
            finally
            {
                gsSizeChangedEvt.GetRemoveMethod(true).Invoke(null, new object[] { onSize });
            }
        }
        finally
        {
            Tools.pivotRotation = origPivotRot;
            Tools.current = origTool;
            EditorSnapSettings.gridSnapEnabled = origGridSnap;
            EditorSnapSettings.snapEnabled = origSnap;
            EditorSnapSettings.rotate = origRot;
            EditorSnapSettings.scale = origScale;
            if (hadX) EditorPrefs.SetFloat("GridSizeX", oldX); else EditorPrefs.DeleteKey("GridSizeX");
            if (hadY) EditorPrefs.SetFloat("GridSizeY", oldY); else EditorPrefs.DeleteKey("GridSizeY");
            if (hadZ) EditorPrefs.SetFloat("GridSizeZ", oldZ); else EditorPrefs.DeleteKey("GridSizeZ");
            if (hadM) EditorPrefs.SetInt("GridMultiplier", oldM); else EditorPrefs.DeleteKey("GridMultiplier");
        }
    }

    static void RecordGridSnappingAndHandles()
    {
        var asm = typeof(EditorApplication).Assembly;
        var gsType = asm.GetType("UnityEditor.GridSnapping");
        var snapPosField = gsType.GetField("snapPosition", k_AnyStatic);
        var activeFuncField = gsType.GetField("activeFunc", k_AnyStatic);
        var activeProp = gsType.GetProperty("active", k_AnyStatic);
        var snapMethod = gsType.GetMethod("Snap", k_AnyStatic);
        var snapSelMethod = gsType.GetMethod("SnapSelectionToGrid", k_AnyStatic);

        var origSnapPos = snapPosField.GetValue(null);
        var origActiveFunc = activeFuncField.GetValue(null);
        var origSelection = Selection.objects;
        bool hadX = EditorPrefs.HasKey("GridSizeX"); float oldX = EditorPrefs.GetFloat("GridSizeX", 1f);
        bool hadY = EditorPrefs.HasKey("GridSizeY"); float oldY = EditorPrefs.GetFloat("GridSizeY", 1f);
        bool hadZ = EditorPrefs.HasKey("GridSizeZ"); float oldZ = EditorPrefs.GetFloat("GridSizeZ", 1f);
        bool hadM = EditorPrefs.HasKey("GridMultiplier"); int oldM = EditorPrefs.GetInt("GridMultiplier", 0);

        var go = new GameObject("SnapTarget");
        try
        {
            snapPosField.SetValue(null, null);
            activeFuncField.SetValue(null, null);
            Row("gridsnap.default_active", (bool)activeProp.GetValue(null));
            Row("gridsnap.default_snap", Vec3((Vector3)snapMethod.Invoke(null, new object[] { new Vector3(1.3f, 2.7f, -0.4f) })));

            activeFuncField.SetValue(null, (Func<bool>)(() => true));
            snapPosField.SetValue(null, (Func<Vector3, Vector3>)(v => new Vector3(Mathf.Floor(v.x), Mathf.Floor(v.y), Mathf.Floor(v.z))));
            Row("gridsnap.custom_active", (bool)activeProp.GetValue(null));
            Row("gridsnap.custom_snap", Vec3((Vector3)snapMethod.Invoke(null, new object[] { new Vector3(1.3f, 2.7f, -0.4f) })));

            // Handles.SnapToGrid + GridSnapping.SnapSelectionToGrid.
            EditorSnapSettings.gridSize = new Vector3(0.5f, 2f, 1f);
            var vecs = new[] { new Vector3(1.3f, 2.7f, -0.6f), new Vector3(-0.2f, 3.1f, 4.4f) };
            Handles.SnapToGrid(vecs, SnapAxis.All);
            Row("handles.snapVec.all_0", Vec3(vecs[0]));
            Row("handles.snapVec.all_1", Vec3(vecs[1]));

            var vecsX = new[] { new Vector3(1.3f, 2.7f, -0.6f) };
            Handles.SnapToGrid(vecsX, SnapAxis.X);
            Row("handles.snapVec.x_0", Vec3(vecsX[0]));

            go.transform.position = new Vector3(1.3f, 2.7f, -0.6f);
            Selection.activeGameObject = go;
            snapSelMethod.Invoke(null, new object[] { SnapAxis.All });
            Row("gridsnap.snapSelection.all", Vec3(go.transform.position));

            go.transform.position = new Vector3(1.3f, 2.7f, -0.6f);
            snapSelMethod.Invoke(null, new object[] { SnapAxis.Y | SnapAxis.Z });
            Row("gridsnap.snapSelection.yz", Vec3(go.transform.position));
        }
        finally
        {
            Selection.objects = origSelection;
            UnityEngine.Object.DestroyImmediate(go);
            snapPosField.SetValue(null, origSnapPos);
            activeFuncField.SetValue(null, origActiveFunc);
            if (hadX) EditorPrefs.SetFloat("GridSizeX", oldX); else EditorPrefs.DeleteKey("GridSizeX");
            if (hadY) EditorPrefs.SetFloat("GridSizeY", oldY); else EditorPrefs.DeleteKey("GridSizeY");
            if (hadZ) EditorPrefs.SetFloat("GridSizeZ", oldZ); else EditorPrefs.DeleteKey("GridSizeZ");
            if (hadM) EditorPrefs.SetInt("GridMultiplier", oldM); else EditorPrefs.DeleteKey("GridMultiplier");
        }
    }

    static void RecordUnsupportedRemaining()
    {
        var unsup = typeof(Unsupported);
        var logs = new List<string>();
        Application.LogCallback onLog = (cond, trace, type) =>
        {
            if (type == LogType.Error || type == LogType.Warning || type == LogType.Exception)
                logs.Add(type + ":" + (cond ?? "").Split('\n')[0].Trim());
        };
        Application.logMessageReceived += onLog;

        bool origSrp = Unsupported.useScriptableRenderPipeline;
        #pragma warning disable 618
        bool origCompress = Unsupported.GetApplicationSettingCompressAssetsOnImport();
        #pragma warning restore 618
        try
        {
            Row("unsup.useSRP.default", origSrp);
            Unsupported.useScriptableRenderPipeline = false;
            Row("unsup.useSRP.false", Unsupported.useScriptableRenderPipeline);
            Unsupported.useScriptableRenderPipeline = true;
            Row("unsup.useSRP.true", Unsupported.useScriptableRenderPipeline);

            logs.Clear();
            Unsupported.SceneTrackerFlushDirty();
            Row("unsup.flushDirty.logs", string.Join(" | ", logs));

            // Drain any prior dirty state from earlier probe sections before measuring TickHierarchyHasChanged.
            var tickHierM = unsup.GetMethod("TickHierarchyHasChanged", k_AnyStatic);
            tickHierM.Invoke(null, null);

            int hierCount = 0;
            Action onHier = () => hierCount++;
            EditorApplication.hierarchyChanged += onHier;
            GameObject dirtyGo1 = null, dirtyGo2 = null, parentGo = null, instRoot = null, instChild = null;
            try
            {
                logs.Clear();
                tickHierM.Invoke(null, null);
                Row("unsup.tickHier.logs", string.Join(" | ", logs));
                Row("unsup.tickHier.clean_1", hierCount);
                tickHierM.Invoke(null, null);
                Row("unsup.tickHier.clean_2", hierCount);

                hierCount = 0;
                dirtyGo1 = new GameObject("Slice12Dirty1");
                tickHierM.Invoke(null, null);
                Row("unsup.tickHier.dirty_1", hierCount);
                tickHierM.Invoke(null, null);
                Row("unsup.tickHier.dirty_2", hierCount);

                hierCount = 0;
                dirtyGo2 = new GameObject("Slice12Dirty2");
                Unsupported.SceneTrackerFlushDirty();
                Row("unsup.flushDirty.hier_after_flush", hierCount);
                tickHierM.Invoke(null, null);
                Row("unsup.flushDirty.hier_after_tick", hierCount);

                // Additional hierarchy mutation controls: Instantiate (root & child), SetActive, SetParent,
                // SetSiblingIndex, go.name, transform.name, DestroyImmediate (child & root).
                parentGo = new GameObject("Slice12Parent");
                tickHierM.Invoke(null, null);

                int TickDelta()
                {
                    int before = hierCount;
                    tickHierM.Invoke(null, null);
                    return hierCount - before;
                }

                instRoot = UnityEngine.Object.Instantiate(dirtyGo1);
                Row("unsup.tickHier.inst_root", TickDelta());

                instChild = UnityEngine.Object.Instantiate(dirtyGo1, parentGo.transform);
                Row("unsup.tickHier.inst_child", TickDelta());

                instChild.SetActive(false);
                Row("unsup.tickHier.set_active", TickDelta());

                instRoot.transform.SetParent(parentGo.transform);
                Row("unsup.tickHier.set_parent", TickDelta());

                instRoot.transform.SetSiblingIndex(0);
                Row("unsup.tickHier.set_sibling", TickDelta());

                instChild.name = "Slice12RenamedGo";
                Row("unsup.tickHier.rename_go", TickDelta());

                instChild.transform.name = "Slice12RenamedTransform";
                Row("unsup.tickHier.rename_transform", TickDelta());

                UnityEngine.Object.DestroyImmediate(instChild);
                instChild = null;
                Row("unsup.tickHier.destroy_child", TickDelta());

                UnityEngine.Object.DestroyImmediate(dirtyGo2);
                dirtyGo2 = null;
                Row("unsup.tickHier.destroy_root", TickDelta());
            }
            finally
            {
                EditorApplication.hierarchyChanged -= onHier;
                if (instChild != null) UnityEngine.Object.DestroyImmediate(instChild);
                if (instRoot != null) UnityEngine.Object.DestroyImmediate(instRoot);
                if (parentGo != null) UnityEngine.Object.DestroyImmediate(parentGo);
                if (dirtyGo1 != null) UnityEngine.Object.DestroyImmediate(dirtyGo1);
                if (dirtyGo2 != null) UnityEngine.Object.DestroyImmediate(dirtyGo2);
                tickHierM.Invoke(null, null);
            }

            #pragma warning disable 618
            Row("unsup.compress.matches_eus", origCompress == EditorUserSettings.compressAssetsOnImport);
            Unsupported.SetApplicationSettingCompressAssetsOnImport(!origCompress);
            Row("unsup.compress.toggled_unsup", Unsupported.GetApplicationSettingCompressAssetsOnImport() == !origCompress);
            Row("unsup.compress.toggled_eus", EditorUserSettings.compressAssetsOnImport == !origCompress);
            #pragma warning restore 618

            logs.Clear();
            Unsupported.ClearSkinCache();
            Row("unsup.clearSkinCache.logs", string.Join(" | ", logs));

            logs.Clear();
            var capMethod = unsup.GetMethod("CaptureScreenshotImmediate", k_AnyStatic);
            capMethod.Invoke(null, new object[] { "unused.png", 0, 0, 1, 1 });
            Row("unsup.captureScreenshot.logs", string.Join(" | ", logs));

            float frameTime = (float)unsup.GetMethod("GetFrameTimeCalculatedForEachEditorPlayerLoop", k_AnyStatic).Invoke(null, null);
            Row("unsup.frameTime.valid", float.IsFinite(frameTime) && frameTime >= 0f);
            bool waiting = (bool)unsup.GetMethod("IsEditorPlayerLoopWaiting", k_AnyStatic).Invoke(null, null);
            Row("unsup.isLoopWaiting", waiting);

            // Submenus queries on our custom Slice12Menu root (unsorted order).
            Row("unsup.getSubmenus.slice12", JoinRaw(Unsupported.GetSubmenus("Slice12Menu")));
            Row("unsup.getSubmenus.missing", JoinRaw(Unsupported.GetSubmenus("Slice12Missing")));
            Row("unsup.getSubmenusLoc.slice12", JoinRaw((string[])unsup.GetMethod("GetSubmenusLocalized", k_AnyStatic).Invoke(null, new object[] { "Slice12Menu" })));
            Row("unsup.getSubmenusSep.slice12", JoinRaw(Unsupported.GetSubmenusIncludingSeparators("Slice12Menu")));
        }
        finally
        {
            Unsupported.useScriptableRenderPipeline = origSrp;
            #pragma warning disable 618
            Unsupported.SetApplicationSettingCompressAssetsOnImport(origCompress);
            #pragma warning restore 618
            Application.logMessageReceived -= onLog;
        }
    }

    static void RecordMenuAndScriptingMenuItem()
    {
        var menuType = typeof(Menu);
        var asm = typeof(EditorApplication).Assembly;
        var smiType = asm.GetType("UnityEditor.ScriptingMenuItem");

        // ScriptingMenuItem struct.
        var smi1 = Activator.CreateInstance(smiType, "A/B", 42, true);
        var smi2 = Activator.CreateInstance(smiType, "C/D", -1, false);
        var smiPath = smiType.GetProperty("path", k_AnyInstance);
        var smiPrio = smiType.GetProperty("priority", k_AnyInstance);
        var smiSep = smiType.GetProperty("isSeparator", k_AnyInstance);
        Row("smi.1", smiPath.GetValue(smi1) + "|" + smiPrio.GetValue(smi1) + "|" + smiSep.GetValue(smi1));
        Row("smi.2", smiPath.GetValue(smi2) + "|" + smiPrio.GetValue(smi2) + "|" + smiSep.GetValue(smi2));

        var existsM = menuType.GetMethod("MenuItemExists", k_AnyStatic);
        var findHkM = menuType.GetMethod("FindHotkeyStartIndex", k_AnyStatic);
        var getHkM = menuType.GetMethod("GetHotkey", k_AnyStatic);
        var setHkM = menuType.GetMethod("SetHotkey", k_AnyStatic);
        var extractM = menuType.GetMethod("ExtractSubmenus", k_AnyStatic);
        var getItemsM = menuType.GetMethod("GetMenuItems", k_AnyStatic);
        var addItemM = menuType.GetMethod("AddMenuItem", k_AnyStatic);
        var removeItemM = menuType.GetMethod("RemoveMenuItem", k_AnyStatic);
        var addSepM = menuType.GetMethod("AddSeparator", k_AnyStatic);
        var rebuildM = menuType.GetMethod("RebuildAllMenus", k_AnyStatic);
        var defaultScM = menuType.GetMethod("GetMenuItemDefaultShortcuts", k_AnyStatic);

        // MenuItemExists.
        Row("menu.exists.itemA", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/ItemA" }));
        Row("menu.exists.itemA_hk", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/ItemA _g" }));
        Row("menu.exists.root", (bool)existsM.Invoke(null, new object[] { "Slice12Menu" }));
        Row("menu.exists.sub", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/Sub" }));
        Row("menu.exists.nested", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/Sub/Nested" }));
        Row("menu.exists.missing", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/Missing" }));
        Row("menu.exists.empty", (bool)existsM.Invoke(null, new object[] { "" }));
        Row("menu.exists.null", (bool)existsM.Invoke(null, new object[] { null }));

        // FindHotkeyStartIndex.
        foreach (var pair in new[] {
            ("itemA", "Slice12Menu/ItemA _g"),
            ("itemB", "Slice12Menu/ItemB %#k"),
            ("plain", "Slice12Menu/Plain"),
            ("underscore_only", "A _"),
            ("amp", "A &x"),
            ("hash", "A #y"),
            ("pct", "A %z"),
            ("caret", "A ^x"),
            ("caret_only", "A ^"),
            ("pct_only", "A %"),
            ("special_key", "A _LEFT"),
            ("multi_mod", "A %#&^a"),
            ("trailing_space", "A _g "),
            ("slash_after_hash", "Tools/Group #1/Open"),
            ("slash_and_hk", "Tools/Group _1/Item _k"),
            ("hash_and_hk", "Tools/Group/Item #1 _k"),
            ("no_mod", "A x"),
            ("double_hk", "A _g _h"),
            ("leading_space_hk", " _g"),
            ("empty", ""),
            ("null", null),
        })
        {
            Row("menu.findHk." + pair.Item1, (int)findHkM.Invoke(null, new object[] { pair.Item2 }));
        }

        // Background thread check for FindHotkeyStartIndex.
        string bgFindHk = "";
        var bgThread = new System.Threading.Thread(() =>
        {
            try { bgFindHk = "ok:" + (int)findHkM.Invoke(null, new object[] { "A _g" }); }
            catch (TargetInvocationException tie) { bgFindHk = "ex:" + (tie.InnerException ?? tie).GetType().Name; }
            catch (Exception ex) { bgFindHk = "ex:" + ex.GetType().Name; }
        });
        bgThread.Start();
        bgThread.Join();
        Row("menu.findHk.bg_thread", bgFindHk);

        // GetHotkey / SetHotkey.
        Row("menu.getHk.itemA", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/ItemA" }) ?? "<null>");
        Row("menu.getHk.itemB", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/ItemB" }) ?? "<null>");
        Row("menu.getHk.plain", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/Plain" }) ?? "<null>");
        Row("menu.getHk.missing", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/Missing" }) ?? "<null>");
        setHkM.Invoke(null, new object[] { "Slice12Menu/Plain", "_p" });
        Row("menu.setHk.plain_set", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/Plain" }) ?? "<null>");
        setHkM.Invoke(null, new object[] { "Slice12Menu/Plain", "" });
        Row("menu.setHk.plain_clear", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/Plain" }) ?? "<null>");
        setHkM.Invoke(null, new object[] { "Slice12Menu/Missing", "_z" });
        Row("menu.setHk.missing", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/Missing" }) ?? "<null>");

        // ExtractSubmenus (unsorted order).
        Row("menu.extract.root", JoinRaw((string[])extractM.Invoke(null, new object[] { "Slice12Menu" })));
        Row("menu.extract.sub", JoinRaw((string[])extractM.Invoke(null, new object[] { "Slice12Menu/Sub" })));
        Row("menu.extract.missing", JoinRaw((string[])extractM.Invoke(null, new object[] { "Slice12Missing" })));

        // GetMenuItems (with and without separators, unsorted order).
        string FormatItemsRaw(Array arr)
        {
            var list = new List<string>();
            foreach (var o in arr)
                list.Add(smiPath.GetValue(o) + "|" + smiSep.GetValue(o) + "|" + smiPrio.GetValue(o));
            return string.Join(";", list);
        }
        Row("menu.getItems.noSep", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Menu", false, false })));
        Row("menu.getItems.withSep", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Menu", true, false })));
        Row("menu.getItems.missing", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Missing", true, false })));

        // Dynamic out-of-order priority ordering.
        addItemM.Invoke(null, new object[] { "Slice12Order/Late", "", false, 40, (Action)(() => { }), null });
        addItemM.Invoke(null, new object[] { "Slice12Order/Early", "", false, 10, (Action)(() => { }), null });
        addItemM.Invoke(null, new object[] { "Slice12Order/Mid", "", false, 25, (Action)(() => { }), null });
        Row("menu.order.dyn", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Order", false, false })));
        removeItemM.Invoke(null, new object[] { "Slice12Order" });

        // Hotkey suffix behavior on GetChecked/SetChecked/GetEnabled + embedded hotkey in AddMenuItem + duplicate AddMenuItem.
        Menu.SetChecked("Slice12Menu/ItemA", true);
        Row("menu.hkLookup.static_checked_base", Menu.GetChecked("Slice12Menu/ItemA"));
        Row("menu.hkLookup.static_checked_hk", Menu.GetChecked("Slice12Menu/ItemA _g"));
        Row("menu.hkLookup.static_enabled_base", Menu.GetEnabled("Slice12Menu/ItemA"));
        Row("menu.hkLookup.static_enabled_hk", Menu.GetEnabled("Slice12Menu/ItemA _g"));
        Menu.SetChecked("Slice12Menu/ItemA _g", false);
        Row("menu.hkLookup.static_after_set_hk", Menu.GetChecked("Slice12Menu/ItemA"));
        Menu.SetChecked("Slice12Menu/ItemA", false);

        int embCalls = 0;
        addItemM.Invoke(null, new object[] { "Slice12Menu/EmbHk _e", "", true, 60, (Action)(() => embCalls++), null });
        Row("menu.embHk.exists_base", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/EmbHk" }));
        Row("menu.embHk.exists_hk", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/EmbHk _e" }));
        Row("menu.embHk.getHk_base", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/EmbHk" }) ?? "<null>");
        Row("menu.embHk.checked_base", Menu.GetChecked("Slice12Menu/EmbHk"));
        Row("menu.embHk.enabled_base", Menu.GetEnabled("Slice12Menu/EmbHk"));
        Row("menu.embHk.exec_hk", EditorApplication.ExecuteMenuItem("Slice12Menu/EmbHk _e") + ":" + embCalls);
        Row("menu.embHk.after_exec_exists", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/EmbHk" }));
        Row("menu.embHk.after_exec_getHk", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/EmbHk" }) ?? "<null>");
        removeItemM.Invoke(null, new object[] { "Slice12Menu/EmbHk" });
        removeItemM.Invoke(null, new object[] { "Slice12Menu/EmbHk _e" });

        // Embedded hotkey + GetMenuItems before ExecuteMenuItem, unrelated ExecuteMenuItem, and collision.
        addItemM.Invoke(null, new object[] { "Slice12Col/Item _e", "", false, 10, (Action)(() => { }), null });
        Row("menu.col.items_before_exec", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Col", false, false })));
        EditorApplication.ExecuteMenuItem("Slice12Col/NoSuchItem");
        Row("menu.col.exists_after_unrelated", (bool)existsM.Invoke(null, new object[] { "Slice12Col/Item" }));
        Row("menu.col.items_after_unrelated", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Col", false, false })));
        addItemM.Invoke(null, new object[] { "Slice12Col/Item", "_a", false, 10, (Action)(() => { }), null });
        Row("menu.col.items_after_dup", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Col", false, false })));
        Row("menu.col.hk_after_dup", (string)getHkM.Invoke(null, new object[] { "Slice12Col/Item" }) ?? "<null>");
        removeItemM.Invoke(null, new object[] { "Slice12Col" });

        // RemoveMenuItem priority recalculation & empty submenu retention/pruning.
        addItemM.Invoke(null, new object[] { "Slice12Rem/Sub/Low", "", false, 10, (Action)(() => { }), null });
        addItemM.Invoke(null, new object[] { "Slice12Rem/Sub/High", "", false, 50, (Action)(() => { }), null });
        addItemM.Invoke(null, new object[] { "Slice12Rem/Mid", "", false, 20, (Action)(() => { }), null });
        removeItemM.Invoke(null, new object[] { "Slice12Rem/Sub/Low" });
        Row("menu.rem.after_low", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Rem", true, false })));
        removeItemM.Invoke(null, new object[] { "Slice12Rem/Sub/High" });
        Row("menu.rem.empty_sub_exists", (bool)existsM.Invoke(null, new object[] { "Slice12Rem/Sub" }));
        Row("menu.rem.after_all_children", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Rem", true, false })));
        removeItemM.Invoke(null, new object[] { "Slice12Rem" });

        // Duplicate AddMenuItem on a clean path (no embedded hotkey): does shortcut update?
        int dupCalls = 0;
        addItemM.Invoke(null, new object[] { "Slice12Menu/DupClean", "_a", true, 61, (Action)(() => dupCalls++), null });
        Row("menu.dupClean.initial_hk", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/DupClean" }) ?? "<null>");
        Row("menu.dupClean.initial_checked", Menu.GetChecked("Slice12Menu/DupClean"));
        addItemM.Invoke(null, new object[] { "Slice12Menu/DupClean", "_b", false, 61, (Action)(() => dupCalls += 10), null });
        Row("menu.dupClean.after_hk", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/DupClean" }) ?? "<null>");
        Row("menu.dupClean.after_checked", Menu.GetChecked("Slice12Menu/DupClean"));
        removeItemM.Invoke(null, new object[] { "Slice12Menu/DupClean" });

        // AddMenuItem + AddSeparator (existing & fresh) + RemoveMenuItem.
        addItemM.Invoke(null, new object[] { "Slice12Menu/Dynamic", "_d", false, 50, (Action)(() => { }), null });
        Row("menu.dyn.exists", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/Dynamic" }));
        Row("menu.dyn.hotkey", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/Dynamic" }) ?? "<null>");
        addSepM.Invoke(null, new object[] { "Slice12Menu/", 25 });
        Row("menu.addSep.existing_items_sep", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Menu", true, false })));
        Row("menu.addSep.existing_items_noSep", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Menu", false, false })));
        Row("menu.addSep.existing_submenus_sep", JoinRaw(Unsupported.GetSubmenusIncludingSeparators("Slice12Menu")));
        addSepM.Invoke(null, new object[] { "Slice12Fresh/Sub/", 25 });
        Row("menu.addSep.fresh_root_exists", (bool)existsM.Invoke(null, new object[] { "Slice12Fresh" }));
        Row("menu.addSep.fresh_sub_exists", (bool)existsM.Invoke(null, new object[] { "Slice12Fresh/Sub" }));
        Row("menu.addSep.fresh_items_sep", FormatItemsRaw((Array)getItemsM.Invoke(null, new object[] { "Slice12Fresh", true, false })));
        Row("menu.addSep.fresh_submenus_sep", JoinRaw(Unsupported.GetSubmenusIncludingSeparators("Slice12Fresh")));
        removeItemM.Invoke(null, new object[] { "Slice12Fresh" });
        removeItemM.Invoke(null, new object[] { "Slice12Menu/Dynamic" });
        Row("menu.dyn.after_remove", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/Dynamic" }));

        // GetMenuItemDefaultShortcuts (normal, pre-populated, null args).
        var scNames = new List<string> { "sentinel" };
        var scKeys = new List<string> { "sentinel_k" };
        defaultScM.Invoke(null, new object[] { scNames, scKeys });
        Row("menu.defaultSc.same_count", scNames.Count == scKeys.Count);
        Row("menu.defaultSc.kept_sentinel", scNames.Contains("sentinel"));
        int idxA = scNames.IndexOf("Slice12Menu/ItemA");
        int idxB = scNames.IndexOf("Slice12Menu/ItemB");
        int idxP = scNames.IndexOf("Slice12Menu/Plain");
        Row("menu.defaultSc.itemA", idxA >= 0 ? scKeys[idxA] : "<absent>");
        Row("menu.defaultSc.itemB", idxB >= 0 ? scKeys[idxB] : "<absent>");
        Row("menu.defaultSc.plain", idxP >= 0 ? scKeys[idxP] : "<absent>");
        string nullScRes;
        try { defaultScM.Invoke(null, new object[] { null, new List<string>() }); nullScRes = "ok"; }
        catch (TargetInvocationException tie) { nullScRes = "ex:" + (tie.InnerException ?? tie).GetType().Name; }
        catch (Exception ex) { nullScRes = "ex:" + ex.GetType().Name; }
        Row("menu.defaultSc.null_names", nullScRes);

        // RebuildAllMenus: check state preservation (checked, hotkey, dynamic item) and menuChanged event.
        Menu.SetChecked("Slice12Menu/ItemA", true);
        setHkM.Invoke(null, new object[] { "Slice12Menu/Plain", "_p" });
        addItemM.Invoke(null, new object[] { "Slice12Menu/PreRebuildDyn", "_d", true, 50, (Action)(() => { }), null });
        int menuChangedCount = 0;
        var menuChangedEvt = menuType.GetEvent("menuChanged", k_AnyStatic);
        Action onMenuChanged = () => menuChangedCount++;
        menuChangedEvt.GetAddMethod(true).Invoke(null, new object[] { onMenuChanged });
        try
        {
            rebuildM.Invoke(null, null);
            Row("menu.rebuild.no_throw", true);
            Row("menu.rebuild.fired_menuChanged", menuChangedCount > 0);
            Row("menu.rebuild.kept_checked", Menu.GetChecked("Slice12Menu/ItemA"));
            Row("menu.rebuild.kept_hotkey", (string)getHkM.Invoke(null, new object[] { "Slice12Menu/Plain" }) ?? "<null>");
            Row("menu.rebuild.kept_dyn", (bool)existsM.Invoke(null, new object[] { "Slice12Menu/PreRebuildDyn" }));
        }
        finally
        {
            menuChangedEvt.GetRemoveMethod(true).Invoke(null, new object[] { onMenuChanged });
            Menu.SetChecked("Slice12Menu/ItemA", false);
            setHkM.Invoke(null, new object[] { "Slice12Menu/Plain", "" });
            removeItemM.Invoke(null, new object[] { "Slice12Menu/PreRebuildDyn" });
        }
    }

    static string JoinRaw(string[] arr)
    {
        if (arr == null) return "<null>";
        return string.Join(";", arr);
    }

    static string Vec3(Vector3 v) =>
        v.x.ToString("R", CultureInfo.InvariantCulture) + "," +
        v.y.ToString("R", CultureInfo.InvariantCulture) + "," +
        v.z.ToString("R", CultureInfo.InvariantCulture);

    static void Row(string key, object value)
    {
        s_Rows.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":");
        if (value == null) s_Rows.Append("null");
        else if (value is bool b) s_Rows.Append(b ? "true" : "false");
        else if (value is int i) s_Rows.Append(i.ToString(CultureInfo.InvariantCulture));
        else if (value is float f) s_Rows.Append(float.IsFinite(f) ? f.ToString("R", CultureInfo.InvariantCulture) : "null");
        else s_Rows.Append('"').Append(Escape(value.ToString())).Append('"');
        s_Rows.Append("}\n");
    }

    static string Escape(string s) => s
        .Replace("\\", "\\\\")
        .Replace("\"", "\\\"")
        .Replace("\r", "\\r")
        .Replace("\n", "\\n");
}
