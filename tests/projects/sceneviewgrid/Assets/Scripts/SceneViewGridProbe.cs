using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEngine;
#if UNITY_EDITOR
using UnityEditor;
using UnityEditor.AnimatedValues;
#endif

public sealed class SceneViewGridProbe : MonoBehaviour
{
    static bool s_Booted;
    static readonly List<string> s_Rows = new List<string>();

    const BindingFlags AnyInstance = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;
    const BindingFlags AnyStatic = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (s_Booted) return;
        s_Booted = true;
        string outDir = Environment.GetEnvironmentVariable("SCENEVIEW_GRID_OUT");
        if (string.IsNullOrEmpty(outDir)) return;

        try
        {
#if UNITY_EDITOR
            RunProbe();
#endif
        }
        catch (Exception e)
        {
            Row("probe.exception", e.GetType().FullName + ":" + e.Message);
        }

        s_Rows.Add("{\"k\":\"complete\",\"v\":true}");
        Directory.CreateDirectory(outDir);
        File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), s_Rows, new UTF8Encoding(false));
        File.WriteAllText(Path.Combine(outDir, "done"), "ok\n", new UTF8Encoding(false));
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    static void Row(string key, object value)
    {
        string text = value == null ? "<null>" : Convert.ToString(value, CultureInfo.InvariantCulture);
        s_Rows.Add("{\"k\":\"" + Esc(key) + "\",\"v\":\"" + Esc(text) + "\"}");
    }

    static string Esc(string s)
    {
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
                default: sb.Append(c); break;
            }
        }
        return sb.ToString();
    }

    static string V3(Vector3 v) => string.Format(CultureInfo.InvariantCulture, "{0:0.####},{1:0.####},{2:0.####}", v.x, v.y, v.z);
    static string V2(Vector2 v) => string.Format(CultureInfo.InvariantCulture, "{0:0.####},{1:0.####}", v.x, v.y);
    static string Col(Color c) => string.Format(CultureInfo.InvariantCulture, "{0:0.####},{1:0.####},{2:0.####},{3:0.####}", c.r, c.g, c.b, c.a);

#if UNITY_EDITOR
    static string TryEx(Action a)
    {
        try { a(); return "ok"; }
        catch (TargetInvocationException tie) when (tie.InnerException != null) { return "EX:" + tie.InnerException.GetType().Name; }
        catch (Exception e) { return "EX:" + e.GetType().Name; }
    }

    static string ParamsStr(object drawGridParams)
    {
        var t = drawGridParams.GetType();
        int id = (int)t.GetField("gridID", AnyInstance).GetValue(drawGridParams);
        var pivot = (Vector3)t.GetField("pivot", AnyInstance).GetValue(drawGridParams);
        var color = (Color)t.GetField("color", AnyInstance).GetValue(drawGridParams);
        var size = (Vector2)t.GetField("size", AnyInstance).GetValue(drawGridParams);
        return string.Format(CultureInfo.InvariantCulture, "id={0};p={1};c={2};s={3}", id, V3(pivot), Col(color), V2(size));
    }

    static void RunProbe()
    {
        var asm = typeof(SceneView).Assembly;
        var svgType = asm.GetType("UnityEditor.SceneViewGrid");
        var axisType = svgType.GetNestedType("GridRenderAxis", BindingFlags.Public | BindingFlags.NonPublic);
        var gridType = svgType.GetNestedType("Grid", BindingFlags.Public | BindingFlags.NonPublic);
        var dgpType = asm.GetType("UnityEditor.DrawGridParameters");
        var gsType = asm.GetType("UnityEditor.GridSettings");

        object axisX = Enum.ToObject(axisType, 0);
        object axisY = Enum.ToObject(axisType, 1);
        object axisZ = Enum.ToObject(axisType, 2);
        object axisAll = Enum.ToObject(axisType, 3);

        var pShowGrid = svgType.GetProperty("showGrid", AnyInstance);
        var pOpacity = svgType.GetProperty("gridOpacity", AnyInstance);
        var pAxis = svgType.GetProperty("gridAxis", AnyInstance);
        var pActiveGrid = svgType.GetProperty("activeGrid", AnyInstance);
        var mUpdateColor = svgType.GetMethod("UpdateGridColor", AnyInstance);
        var mOnEnable = svgType.GetMethod("OnEnable", AnyInstance);
        var mOnDisable = svgType.GetMethod("OnDisable", AnyInstance);
        var mSetAll = svgType.GetMethod("SetAllGridsPivot", AnyInstance);
        var mSetPivot = svgType.GetMethod("SetPivot", AnyInstance);
        var mGetPivot = svgType.GetMethod("GetPivot", AnyInstance);
        var mResetPivot = svgType.GetMethod("ResetPivot", AnyInstance);
        var mUpdateVis = svgType.GetMethod("UpdateGridsVisibility", AnyInstance);
        var mSkipFading = svgType.GetMethod("SkipFading", AnyInstance);
        var mPrepare = svgType.GetMethod("PrepareGridRender", AnyInstance);
        var mReset = svgType.GetMethod("Reset", AnyInstance);
        var eVisChanged = svgType.GetEvent("gridVisibilityChanged", AnyInstance);
        var eAxisChanged = svgType.GetEvent("gridRenderAxisChanged", AnyInstance);
        var fViewGridColor = svgType.GetField("kViewGridColor", AnyStatic);

        var pGridFade = gridType.GetProperty("fade", AnyInstance);
        var pGridColor = gridType.GetProperty("color", AnyInstance);
        var pGridPivot = gridType.GetProperty("pivot", AnyInstance);
        var pGridSize = gridType.GetProperty("size", AnyInstance);
        var mGridPrepare = gridType.GetMethod("PrepareGridRender", AnyInstance);

        var pSvGrids = typeof(SceneView).GetProperty("sceneViewGrids", AnyInstance);
        var mSvResetPivot = typeof(SceneView).GetMethod("ResetGridPivot", AnyInstance);
        var pGsSize = gsType.GetProperty("size", AnyStatic);
        var mGsReset = gsType.GetMethod("ResetGridSettings", AnyStatic);

        // 1. Constants & kViewGridColor
        Row("const.defaultGridOpacity", svgType.GetField("defaultGridOpacity", AnyStatic).GetRawConstantValue());
        Row("const.defaultRenderAxis", (int)svgType.GetField("defaultRenderAxis", AnyStatic).GetRawConstantValue());
        Row("const.defaultShowGrid", svgType.GetField("defaultShowGrid", AnyStatic).GetRawConstantValue());
        var prefColor = fViewGridColor.GetValue(null);
        var prefColorProp = prefColor.GetType().GetProperty("Color", AnyInstance);
        var prefNameProp = prefColor.GetType().GetProperty("Name", AnyInstance);
        Row("kViewGridColor.name", prefNameProp.GetValue(prefColor));
        Row("kViewGridColor.color", Col((Color)prefColorProp.GetValue(prefColor)));

        // 2. Standalone SceneViewGrid defaults, properties, events, pivots, activeGrid, Reset
        object g = Activator.CreateInstance(svgType);
        Row("new.showGrid", pShowGrid.GetValue(g));
        Row("new.gridOpacity", pOpacity.GetValue(g));
        Row("new.gridAxis", pAxis.GetValue(g).ToString());
        Row("new.pivotX", V3((Vector3)mGetPivot.Invoke(g, new[] { axisX })));
        Row("new.pivotY", V3((Vector3)mGetPivot.Invoke(g, new[] { axisY })));
        Row("new.pivotZ", V3((Vector3)mGetPivot.Invoke(g, new[] { axisZ })));
        Row("new.pivotAll", V3((Vector3)mGetPivot.Invoke(g, new[] { axisAll })));
        Row("new.activeIsY", ReferenceEquals(pActiveGrid.GetValue(g), svgType.GetField("yGrid", AnyInstance).GetValue(g)));

        var activeGrid0 = pActiveGrid.GetValue(g);
        var activeFade0 = (AnimBool)pGridFade.GetValue(activeGrid0);
        Row("new.yGrid.fadeValue", activeFade0.value);
        Row("new.yGrid.fadeTarget", activeFade0.target);
        Row("new.yGrid.color", Col((Color)pGridColor.GetValue(activeGrid0)));
        Row("new.yGrid.size", V2((Vector2)pGridSize.GetValue(activeGrid0)));

        // gridOpacity clamping
        pOpacity.SetValue(g, -0.5f);
        Row("opacity.neg", pOpacity.GetValue(g));
        pOpacity.SetValue(g, 1.75f);
        Row("opacity.over", pOpacity.GetValue(g));
        pOpacity.SetValue(g, 0.25f);
        Row("opacity.mid", pOpacity.GetValue(g));

        // Events: idempotent sets do NOT fire; changed sets DO fire
        int visCount = 0; bool lastVis = true;
        Action<bool> visHandler = b => { visCount++; lastVis = b; };
        eVisChanged.GetAddMethod(true).Invoke(g, new object[] { visHandler });
        pShowGrid.SetValue(g, true); // no-op
        Row("evt.vis.noopCount", visCount);
        pShowGrid.SetValue(g, false);
        Row("evt.vis.changedCount", visCount);
        Row("evt.vis.changedVal", lastVis);

        var genericOnAxis = typeof(SceneViewGridProbe).GetMethod(nameof(OnAxisChanged), AnyStatic).MakeGenericMethod(axisType);
        var axisHandler = Delegate.CreateDelegate(eAxisChanged.EventHandlerType, genericOnAxis);
        s_AxisCount = 0; s_LastAxis = "";
        eAxisChanged.GetAddMethod(true).Invoke(g, new object[] { axisHandler });
        pAxis.SetValue(g, axisY); // no-op
        Row("evt.axis.noopCount", s_AxisCount);
        pAxis.SetValue(g, axisX);
        Row("evt.axis.afterX.count", s_AxisCount);
        Row("evt.axis.afterX.val", s_LastAxis);
        Row("active.X", ReferenceEquals(pActiveGrid.GetValue(g), svgType.GetField("xGrid", AnyInstance).GetValue(g)));
        pAxis.SetValue(g, axisZ);
        Row("active.Z", ReferenceEquals(pActiveGrid.GetValue(g), svgType.GetField("zGrid", AnyInstance).GetValue(g)));
        pAxis.SetValue(g, axisAll);
        Row("active.AllIsY", ReferenceEquals(pActiveGrid.GetValue(g), svgType.GetField("yGrid", AnyInstance).GetValue(g)));

        // Pivot methods
        mSetPivot.Invoke(g, new[] { axisX, (object)new Vector3(1, 2, 3) });
        mSetPivot.Invoke(g, new[] { axisY, (object)new Vector3(4, 5, 6) });
        mSetPivot.Invoke(g, new[] { axisZ, (object)new Vector3(7, 8, 9) });
        mSetPivot.Invoke(g, new[] { axisAll, (object)new Vector3(99, 99, 99) }); // ignored for All
        Row("pivot.afterSet.X", V3((Vector3)mGetPivot.Invoke(g, new[] { axisX })));
        Row("pivot.afterSet.Y", V3((Vector3)mGetPivot.Invoke(g, new[] { axisY })));
        Row("pivot.afterSet.Z", V3((Vector3)mGetPivot.Invoke(g, new[] { axisZ })));
        Row("pivot.afterSet.All", V3((Vector3)mGetPivot.Invoke(g, new[] { axisAll })));

        mResetPivot.Invoke(g, new[] { axisY });
        Row("pivot.afterResetY.X", V3((Vector3)mGetPivot.Invoke(g, new[] { axisX })));
        Row("pivot.afterResetY.Y", V3((Vector3)mGetPivot.Invoke(g, new[] { axisY })));
        Row("pivot.afterResetY.Z", V3((Vector3)mGetPivot.Invoke(g, new[] { axisZ })));

        mSetAll.Invoke(g, new object[] { new Vector3(1.4f, 2.6f, -3.2f) });
        Row("pivot.afterSetAll.X", V3((Vector3)mGetPivot.Invoke(g, new[] { axisX })));
        Row("pivot.afterSetAll.Y", V3((Vector3)mGetPivot.Invoke(g, new[] { axisY })));
        Row("pivot.afterSetAll.Z", V3((Vector3)mGetPivot.Invoke(g, new[] { axisZ })));

        mResetPivot.Invoke(g, new[] { axisAll });
        Row("pivot.afterResetAll.X", V3((Vector3)mGetPivot.Invoke(g, new[] { axisX })));
        Row("pivot.afterResetAll.Y", V3((Vector3)mGetPivot.Invoke(g, new[] { axisY })));
        Row("pivot.afterResetAll.Z", V3((Vector3)mGetPivot.Invoke(g, new[] { axisZ })));

        // Reset() restores opacity, showGrid, gridAxis and fires events
        mReset.Invoke(g, null);
        Row("reset.showGrid", pShowGrid.GetValue(g));
        Row("reset.gridOpacity", pOpacity.GetValue(g));
        Row("reset.gridAxis", pAxis.GetValue(g).ToString());
        Row("reset.visCount", visCount);
        Row("reset.axisCount", s_AxisCount);

        eVisChanged.GetRemoveMethod(true).Invoke(g, new object[] { visHandler });
        eAxisChanged.GetRemoveMethod(true).Invoke(g, new object[] { axisHandler });

        // 3. UpdateGridColor + Grid.PrepareGridRender + UpdateGridsVisibility + SkipFading + PrepareGridRender
        var prevGsSize = (Vector3)pGsSize.GetValue(null);
        var camGo = new GameObject("GridProbeCam");
        var cam = camGo.AddComponent<Camera>();
        try
        {
            pGsSize.SetValue(null, new Vector3(2f, 4f, 8f));
            mUpdateColor.Invoke(g, null);
            var xGrid = svgType.GetField("xGrid", AnyInstance).GetValue(g);
            var yGrid = svgType.GetField("yGrid", AnyInstance).GetValue(g);
            var zGrid = svgType.GetField("zGrid", AnyInstance).GetValue(g);
            Row("updateColor.X", Col((Color)pGridColor.GetValue(xGrid)));
            Row("updateColor.Y", Col((Color)pGridColor.GetValue(yGrid)));
            Row("updateColor.Z", Col((Color)pGridColor.GetValue(zGrid)));

            // Perspective mode: X, Y, Z, All
            mSetPivot.Invoke(g, new[] { axisX, (object)new Vector3(1, 0, 0) });
            mSetPivot.Invoke(g, new[] { axisY, (object)new Vector3(0, 2, 0) });
            mSetPivot.Invoke(g, new[] { axisZ, (object)new Vector3(0, 0, 3) });

            pAxis.SetValue(g, axisX);
            mUpdateVis.Invoke(g, new object[] { Quaternion.identity, false });
            mSkipFading.Invoke(g, null);
            Row("persp.X.fades", string.Format(CultureInfo.InvariantCulture, "{0},{1},{2}",
                ((AnimBool)pGridFade.GetValue(xGrid)).faded,
                ((AnimBool)pGridFade.GetValue(yGrid)).faded,
                ((AnimBool)pGridFade.GetValue(zGrid)).faded));
            Row("persp.X.params", ParamsStr(mPrepare.Invoke(g, new object[] { cam, Vector3.zero, Quaternion.identity, 10f, false })));

            pAxis.SetValue(g, axisY);
            mUpdateVis.Invoke(g, new object[] { Quaternion.identity, false });
            mSkipFading.Invoke(g, null);
            Row("persp.Y.params", ParamsStr(mPrepare.Invoke(g, new object[] { cam, Vector3.zero, Quaternion.identity, 10f, false })));

            pAxis.SetValue(g, axisZ);
            mUpdateVis.Invoke(g, new object[] { Quaternion.identity, false });
            mSkipFading.Invoke(g, null);
            Row("persp.Z.params", ParamsStr(mPrepare.Invoke(g, new object[] { cam, Vector3.zero, Quaternion.identity, 10f, false })));

            pAxis.SetValue(g, axisAll);
            mUpdateVis.Invoke(g, new object[] { Quaternion.identity, false });
            mSkipFading.Invoke(g, null);
            Row("persp.All.params", ParamsStr(mPrepare.Invoke(g, new object[] { cam, Vector3.zero, Quaternion.identity, 10f, false })));

            // Orthographic mode: aligned along -Z (forward), -Y (down), -X (left), and shallow angle (< 0.15)
            pAxis.SetValue(g, axisY);
            cam.transform.rotation = Quaternion.identity; // forward = (0,0,1) -> Z grid
            mUpdateVis.Invoke(g, new object[] { cam.transform.rotation, true });
            mSkipFading.Invoke(g, null);
            Row("ortho.fwdZ.params", ParamsStr(mPrepare.Invoke(g, new object[] { cam, Vector3.zero, cam.transform.rotation, 10f, true })));

            cam.transform.rotation = Quaternion.LookRotation(Vector3.down, Vector3.forward);
            mUpdateVis.Invoke(g, new object[] { cam.transform.rotation, true });
            mSkipFading.Invoke(g, null);
            Row("ortho.downY.params", ParamsStr(mPrepare.Invoke(g, new object[] { cam, Vector3.zero, cam.transform.rotation, 10f, true })));

            cam.transform.rotation = Quaternion.LookRotation(Vector3.right, Vector3.up);
            mUpdateVis.Invoke(g, new object[] { cam.transform.rotation, true });
            mSkipFading.Invoke(g, null);
            Row("ortho.rightX.params", ParamsStr(mPrepare.Invoke(g, new object[] { cam, Vector3.zero, cam.transform.rotation, 10f, true })));

            // Shallow angle in ortho with gridAxis=Y: fwd.y = sin(5 deg) ~ 0.087 < 0.15 -> hidden (default DrawGridParameters)
            cam.transform.rotation = Quaternion.Euler(5f, 0f, 0f);
            pAxis.SetValue(g, axisY);
            mUpdateVis.Invoke(g, new object[] { cam.transform.rotation, true });
            mSkipFading.Invoke(g, null);
            Row("ortho.shallowY.params", ParamsStr(mPrepare.Invoke(g, new object[] { cam, Vector3.zero, cam.transform.rotation, 10f, true })));

            // Steeper angle in ortho with gridAxis=Y: fwd.y = sin(30 deg) = 0.5 >= 0.15 -> Y grid shown
            cam.transform.rotation = Quaternion.Euler(30f, 0f, 0f);
            mUpdateVis.Invoke(g, new object[] { cam.transform.rotation, true });
            mSkipFading.Invoke(g, null);
            Row("ortho.steepY.params", ParamsStr(mPrepare.Invoke(g, new object[] { cam, Vector3.zero, cam.transform.rotation, 10f, true })));

            // showGrid = false hides all fades
            pShowGrid.SetValue(g, false);
            mUpdateVis.Invoke(g, new object[] { Quaternion.identity, false });
            mSkipFading.Invoke(g, null);
            Row("hidden.fades", string.Format(CultureInfo.InvariantCulture, "{0},{1},{2}",
                ((AnimBool)pGridFade.GetValue(xGrid)).faded,
                ((AnimBool)pGridFade.GetValue(yGrid)).faded,
                ((AnimBool)pGridFade.GetValue(zGrid)).faded));

            // 4. SceneView wiring: CreateInstance<SceneView>(), sceneViewGrids, showGrid, gridVisibilityChanged, ResetGridPivot, GridSettings.sizeChanged, Instantiate clone, OnDisable
            var sv = ScriptableObject.CreateInstance<SceneView>();
            try
            {
                var svGrid = pSvGrids.GetValue(sv);
                Row("sv.sceneViewGrids.nonNull", svGrid != null);
                Row("sv.showGrid.default", sv.showGrid);
                Row("sv.grid.showGrid.default", pShowGrid.GetValue(svGrid));
                Row("sv.grid.gridAxis.default", pAxis.GetValue(svGrid).ToString());
                Row("sv.grid.opacity.default", pOpacity.GetValue(svGrid));
                Row("sv.grid.xColor", Col((Color)pGridColor.GetValue(svgType.GetField("xGrid", AnyInstance).GetValue(svGrid))));

                // Mutating sv.showGrid updates sv.sceneViewGrids.showGrid and fires both events
                int svVisCount = 0; bool svLastVis = true;
                int innerVisCount = 0; bool innerLastVis = true;
                Action<bool> svVisH = b => { svVisCount++; svLastVis = b; };
                Action<bool> innerVisH = b => { innerVisCount++; innerLastVis = b; };
                sv.gridVisibilityChanged += svVisH;
                eVisChanged.GetAddMethod(true).Invoke(svGrid, new object[] { innerVisH });

                sv.showGrid = false;
                Row("sv.setFalse.svShowGrid", sv.showGrid);
                Row("sv.setFalse.gridShowGrid", pShowGrid.GetValue(svGrid));
                Row("sv.setFalse.svEvt", svVisCount + ":" + svLastVis);
                Row("sv.setFalse.innerEvt", innerVisCount + ":" + innerLastVis);

                // Mutating svGrid.showGrid directly propagates to sv.showGrid and sv.gridVisibilityChanged
                pShowGrid.SetValue(svGrid, true);
                Row("sv.innerSetTrue.svShowGrid", sv.showGrid);
                Row("sv.innerSetTrue.svEvt", svVisCount + ":" + svLastVis);

                sv.gridVisibilityChanged -= svVisH;
                eVisChanged.GetRemoveMethod(true).Invoke(svGrid, new object[] { innerVisH });

                // GridSettings.sizeChanged snaps SceneView's grid pivots while enabled
                mSetAll.Invoke(svGrid, new object[] { new Vector3(1.4f, 2.6f, -3.2f) });
                pGsSize.SetValue(null, new Vector3(1f, 2f, 4f));
                Row("sv.snapOnSizeChanged.X", V3((Vector3)mGetPivot.Invoke(svGrid, new[] { axisX })));
                Row("sv.snapOnSizeChanged.Y", V3((Vector3)mGetPivot.Invoke(svGrid, new[] { axisY })));
                Row("sv.snapOnSizeChanged.Z", V3((Vector3)mGetPivot.Invoke(svGrid, new[] { axisZ })));

                // ResetGridPivot resets all 3 axes to zero
                mSvResetPivot.Invoke(sv, null);
                Row("sv.resetGridPivot.X", V3((Vector3)mGetPivot.Invoke(svGrid, new[] { axisX })));
                Row("sv.resetGridPivot.Y", V3((Vector3)mGetPivot.Invoke(svGrid, new[] { axisY })));
                Row("sv.resetGridPivot.Z", V3((Vector3)mGetPivot.Invoke(svGrid, new[] { axisZ })));

                // Cloning a SceneView preserves m_Grid (showGrid, gridAxis, gridOpacity) and resets pivot in OnEnable
                sv.showGrid = false;
                pAxis.SetValue(svGrid, axisZ);
                pOpacity.SetValue(svGrid, 0.75f);
                mSetAll.Invoke(svGrid, new object[] { new Vector3(5, 6, 7) });
                var clone = Instantiate(sv);
                try
                {
                    var cloneGrid = pSvGrids.GetValue(clone);
                    Row("sv.clone.distinctGrid", !ReferenceEquals(svGrid, cloneGrid));
                    Row("sv.clone.showGrid", clone.showGrid);
                    Row("sv.clone.gridAxis", pAxis.GetValue(cloneGrid).ToString());
                    Row("sv.clone.gridOpacity", pOpacity.GetValue(cloneGrid));
                    Row("sv.clone.pivotAfterOnEnable", V3((Vector3)mGetPivot.Invoke(cloneGrid, new[] { axisX })));
                }
                finally
                {
                    DestroyImmediate(clone);
                }

                // After OnDisable, GridSettings.sizeChanged no longer snaps sv's pivots
                mSetAll.Invoke(svGrid, new object[] { new Vector3(1.4f, 2.6f, -3.2f) });
                sv.OnDisable();
                pGsSize.SetValue(null, new Vector3(3f, 3f, 3f));
                Row("sv.afterOnDisable.pivotUnsnapped", V3((Vector3)mGetPivot.Invoke(svGrid, new[] { axisX })));
                // Re-enable before DestroyImmediate so OnDisable runs cleanly once
                sv.OnEnable();
            }
            finally
            {
                DestroyImmediate(sv);
            }
        }
        finally
        {
            pGsSize.SetValue(null, prevGsSize);
            DestroyImmediate(camGo);
        }
    }

    static int s_AxisCount;
    static string s_LastAxis;
    static void OnAxisChanged<T>(T axis)
    {
        s_AxisCount++;
        s_LastAxis = axis.ToString();
    }
#endif
}
